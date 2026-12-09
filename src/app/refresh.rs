//! Status refreshes: generation that retires obsolete replies, coalesced external changes,
//! fallback timer, and what finished refresh reloads in each view. History keeps its own
//! generation, moved only by refreshes that can change refs or HEAD.
use crate::app::chrome::Notice;
use std::time::{Duration, Instant};

use crate::repository::path::storage_bytes;
use rootcause::Report;

use crate::app::{View, diff::DiffPreview, update::Reducer};
use crate::paths::Expansion;
use crate::repository::{Command, REVERT_IN_PROGRESS, RepositoryError, RevertStatus, StatusItem};

const FALLBACK_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

pub(crate) use crate::repository::RefreshScope;

/// The reads a completed write needs once its Status refresh is admitted.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::app) enum WriteRefresh {
    Status,
    History,
    HistoryAndBranches,
}

/// External changes and writes share one Status refresh but need different follow-ups.
struct PendingRefresh {
    external: RefreshScope,
    write: Option<WriteRefresh>,
    denied: bool,
}

impl PendingRefresh {
    const EMPTY: Self = Self {
        external: RefreshScope::None,
        write: None,
        denied: false,
    };

    const fn is_empty(&self) -> bool {
        matches!(self.external, RefreshScope::None) && self.write.is_none()
    }
}

/// Repository refresh bookkeeping; generation retires replies to older refreshes.
pub(in crate::app) struct RefreshState {
    pub(in crate::app) generation: u64,
    /// Last refresh generation that could have moved refs or HEAD; History loads under it.
    pub(in crate::app) history_generation: u64,
    pub(in crate::app) last_fallback: Instant,
    pending: PendingRefresh,
    pub(in crate::app) status_in_flight: bool,
}

impl RefreshState {
    pub(in crate::app) const fn new(now: Instant) -> Self {
        Self {
            generation: 0,
            history_generation: 0,
            last_fallback: now,
            pending: PendingRefresh::EMPTY,
            status_in_flight: false,
        }
    }
}

impl Reducer<'_> {
    pub(in crate::app) fn reload(&mut self) {
        if self.request_status_refresh() {
            self.retire_history();
            self.finish_reload();
        }
    }

    pub(in crate::app) fn reload_after_write(&mut self, refresh: WriteRefresh) {
        // Unlike watch event, completed write can immediately supersede refresh that was
        // already queued. If denied, leave that generation eligible to complete.
        self.app.refresh.pending.write = self.app.refresh.pending.write.max(Some(refresh));
        self.try_pending_refresh();
    }

    fn finish_reload(&mut self) {
        self.app.refresh.last_fallback = self.now;
        self.app.diff.open(DiffPreview::Empty);
    }

    /// Queues status refresh under next generation. Only accepted refresh publishes that
    /// generation; full queue keeps current one, so its reply still completes it.
    pub(in crate::app) fn request_status_refresh(&mut self) -> bool {
        if self.app.view == View::Files {
            self.reload_files();
        }
        let generation = self.app.refresh.generation.wrapping_add(1);
        if self
            .queue_repository(Command::Refresh { generation })
            .is_err()
        {
            return false;
        }
        self.app.refresh.generation = generation;
        self.app.diff.retire_status_request();
        self.app.refresh.status_in_flight = true;
        true
    }

    /// Makes admitted refresh's generation History's, so pages of older loads are dropped.
    fn retire_history(&mut self) {
        self.app.refresh.history_generation = self.app.refresh.generation;
        self.app.history.retire_page();
    }

    pub(in crate::app) fn schedule_external_refresh(&mut self, refresh: RefreshScope) {
        self.app.refresh.pending.external.merge(refresh);
        self.flush_pending_refresh();
    }

    fn flush_pending_refresh(&mut self) -> bool {
        // Initial denial reports full queue and may reload Files independently.
        // Once denied, retries wait for room instead of repeating those side effects.
        let pending = &self.app.refresh.pending;
        if self.app.refresh.status_in_flight
            || pending.is_empty()
            || pending.denied && !self.has_repository_capacity()
        {
            return false;
        }
        self.try_pending_refresh()
    }

    fn try_pending_refresh(&mut self) -> bool {
        if !self.request_status_refresh() {
            self.app.refresh.pending.denied = true;
            return false;
        }
        let pending = std::mem::replace(&mut self.app.refresh.pending, PendingRefresh::EMPTY);
        if pending.write.is_some() {
            self.finish_reload();
        }
        let history_changed = pending.write >= Some(WriteRefresh::History)
            || pending.external == RefreshScope::History;
        if history_changed {
            self.retire_history();
        }
        if pending.write >= Some(WriteRefresh::History)
            || pending.external == RefreshScope::History
                && (self.app.view == View::History || !self.app.history.rows().is_empty())
        {
            self.request_history();
        }
        if pending.write == Some(WriteRefresh::HistoryAndBranches)
            || pending.external != RefreshScope::None && self.app.history.branches.open
        {
            self.request_branches();
        }
        if history_changed {
            self.invalidate_branch_review();
        }
        true
    }

    pub(in crate::app) fn tick(&mut self) -> bool {
        let operation_active = self.app.operations.running();
        let fallback_due =
            self.now.duration_since(self.app.refresh.last_fallback) >= FALLBACK_REFRESH_INTERVAL;
        let refresh_changed = if fallback_due {
            self.app.refresh.last_fallback = self.now;
            self.schedule_external_refresh(RefreshScope::History);
            true
        } else {
            self.has_repository_capacity() && self.flush_pending_refresh()
        };
        self.retry_history_search();
        self.retry_branch_review();
        self.retry_stale_tickets();
        self.app.reveal_confirmation() || operation_active || refresh_changed
    }

    /// Installs current refresh's Status rows, then reloads what shown view needs.
    pub(in crate::app) fn complete_refresh(
        &mut self,
        generation: u64,
        unstaged: Vec<StatusItem>,
        staged: Vec<StatusItem>,
        revert: RevertStatus,
    ) -> bool {
        if generation != self.app.refresh.generation {
            return false;
        }
        let entries = |items: Vec<StatusItem>| {
            items
                .into_iter()
                .map(|item| (storage_bytes(&item.path).into_owned(), item.status))
        };
        self.app
            .status
            .unstaged_tree
            .replace(entries(unstaged), Expansion::Expanded);
        self.app
            .status
            .staged_tree
            .replace(entries(staged), Expansion::Expanded);
        self.app.operations.revert = revert;
        if revert != RevertStatus::InProgress
            && self.app.chrome.message() == Some(REVERT_IN_PROGRESS)
        {
            self.app.chrome.clear_notice();
        }
        self.app.refresh.status_in_flight = false;
        match self.app.view {
            View::Status => self.request_selected_diff(),
            View::History if self.app.history.detail.open => {
                self.request_history_diff();
            }
            View::History | View::Files | View::Tickets => {}
        }
        self.flush_pending_refresh();
        if self.app.view == View::History
            && self.app.history.generation != Some(self.app.refresh.history_generation)
        {
            self.request_history();
        }
        true
    }

    pub(in crate::app) fn fail_refresh(
        &mut self,
        generation: u64,
        error: &Report<RepositoryError>,
    ) -> bool {
        if generation != self.app.refresh.generation {
            return false;
        }
        self.app.refresh.status_in_flight = false;
        self.app.chrome.notify(Notice::report(error));
        self.flush_pending_refresh();
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::app::tests::{completed, input, key, send, status_reply, unopened_settings};
    use crate::app::{App, Effect, Message, RenderMetrics, RepositoryMessage, View};
    use crate::repository::files::{FileLoad, FilesError, Request};
    use crate::repository::{Command, Completion, RefreshScope, RepositoryError};
    use crossterm::event::KeyCode;
    use rootcause::Report;
    use std::time::{Duration, Instant};

    const QUEUE_FULL: &str = "repository operation queue is full";

    fn started(view: View) -> App {
        let mut app = App::new(unopened_settings(), view, Instant::now());
        send(&mut app, Message::Start);
        app
    }

    fn send_full(app: &mut App, message: Message) -> Vec<Effect> {
        app.update(message, Instant::now(), 0, RenderMetrics::default())
            .effects
    }

    fn watched() -> Message {
        Message::Repository(RepositoryMessage::Changed(RefreshScope::Status))
    }

    fn refreshes(effects: &[Effect]) -> bool {
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Repository(Command::Refresh { .. })))
    }

    #[test]
    fn refused_reload_leaves_the_accepted_refresh_to_complete() {
        let failed = || Completion::RefreshFailed {
            generation: 1,
            error: Report::new(RepositoryError::Operation("fixture error")),
        };
        for reply in [status_reply(1, Vec::new(), Vec::new()), failed()] {
            let mut app = started(View::Status);
            assert!(send_full(&mut app, input(key(KeyCode::Char('R')))).is_empty());
            assert_eq!(app.chrome.message(), Some(QUEUE_FULL));

            send(&mut app, completed(reply));
            assert!(refreshes(&send(&mut app, watched())));
        }
    }

    #[test]
    fn watch_during_a_refresh_waits_for_its_reply() {
        let mut app = started(View::Status);
        assert!(send(&mut app, watched()).is_empty());
        let effects = send(&mut app, completed(status_reply(1, Vec::new(), Vec::new())));
        assert!(refreshes(&effects));
    }

    #[test]
    fn refused_refresh_retries_on_tick_without_repeating_the_files_load() {
        let mut app = App::new(unopened_settings(), View::Files, Instant::now());
        let started = send(&mut app, Message::Start);
        let Some(Effect::Files(old)) = started.first() else {
            panic!("expected a Files load");
        };
        send(&mut app, completed(status_reply(1, Vec::new(), Vec::new())));

        let refused = send_full(&mut app, watched());
        let [Effect::Files(current)] = refused.as_slice() else {
            panic!("expected only Files to reload");
        };
        assert_eq!(app.chrome.message(), Some(QUEUE_FULL));
        let failed = |request: &Request, message| {
            Message::Files(FileLoad::Failed {
                request: request.clone(),
                error: Report::new(FilesError::Operation(message)),
            })
        };
        let metrics = RenderMetrics::default();
        let now = Instant::now();
        assert!(!app.update(failed(old, "obsolete"), now, 0, metrics).changed);
        assert!(
            app.update(failed(current, "current"), now, 0, metrics)
                .changed
        );

        assert!(send_full(&mut app, Message::Tick).is_empty());
        assert!(matches!(
            send(&mut app, Message::Tick).as_slice(),
            [
                Effect::Files(_),
                Effect::Repository(Command::Refresh { .. })
            ]
        ));
    }

    #[test]
    fn fallback_refreshes_a_minute_after_the_last_reload() {
        let now = Instant::now();
        let at = |seconds| now.checked_add(Duration::from_secs(seconds)).unwrap();
        let metrics = RenderMetrics::default();
        let mut app = App::new(unopened_settings(), View::Status, now);
        app.update(Message::Start, now, 1, metrics);
        let status = completed(status_reply(1, Vec::new(), Vec::new()));
        app.update(status, now, 1, metrics);

        assert!(
            app.update(Message::Tick, at(59), 1, metrics)
                .effects
                .is_empty()
        );
        let fallback = app.update(Message::Tick, at(60), 1, metrics);
        assert!(refreshes(&fallback.effects));
    }
}
