//! Status refreshes: the generation that retires obsolete replies, coalesced external
//! changes, the fallback timer, and what a finished refresh reloads in each view.
use crate::app::chrome::Notice;
use std::time::{Duration, Instant};

use crate::repository::path::storage_bytes;
use rootcause::Report;

use crate::app::{View, diff::DiffPreview, history::PageLoad, update::Reducer};
use crate::paths::Expansion;
use crate::repository::{Command, REVERT_IN_PROGRESS, RepositoryError, RevertStatus, StatusItem};

const FALLBACK_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

pub(crate) use crate::repository::RefreshScope;

/// The dependent reads a completed write needs after its Status refresh is admitted.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::app) enum WriteRefresh {
    Status,
    History,
    HistoryAndBranches,
}

/// Both sources can be satisfied by the same Status refresh, but have different follow-ups.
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

/// Repository refresh bookkeeping; the generation retires replies to older refreshes.
pub(in crate::app) struct RefreshState {
    pub(in crate::app) generation: u64,
    pub(in crate::app) last_fallback: Instant,
    pending: PendingRefresh,
    pub(in crate::app) status_in_flight: bool,
}

impl RefreshState {
    pub(in crate::app) const fn new(now: Instant) -> Self {
        Self {
            generation: 0,
            last_fallback: now,
            pending: PendingRefresh::EMPTY,
            status_in_flight: false,
        }
    }
}

impl Reducer<'_> {
    pub(in crate::app) fn reload(&mut self) {
        if self.request_status_refresh() {
            self.finish_reload();
        }
    }

    pub(in crate::app) fn reload_after_write(&mut self, refresh: WriteRefresh) {
        // Unlike a watch event, a completed write can immediately supersede a refresh
        // that was already queued. If denied, leave that generation eligible to complete.
        self.app.refresh.pending.write = self.app.refresh.pending.write.max(Some(refresh));
        self.try_pending_refresh();
    }

    fn finish_reload(&mut self) {
        self.app.refresh.last_fallback = self.now;
        self.app.diff.open(DiffPreview::Empty);
    }

    /// Queues a status refresh under the next generation. Only an accepted refresh publishes
    /// that generation; a full queue keeps the current one, so its reply still completes it.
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
        // A page still loading belongs to the previous generation; its reply is dropped.
        if self.app.history.page == PageLoad::Loading {
            self.app.history.page = PageLoad::Idle;
        }
        true
    }

    pub(in crate::app) fn schedule_external_refresh(&mut self, refresh: RefreshScope) {
        self.app.refresh.pending.external.merge(refresh);
        self.flush_pending_refresh();
    }

    fn flush_pending_refresh(&mut self) -> bool {
        // An initial denial reports the full queue and may reload Files independently.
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
        if pending.write >= Some(WriteRefresh::History) || pending.external == RefreshScope::History
        {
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

    /// Installs the current refresh's Status rows, then reloads what the shown view needs.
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
            && self.app.history.generation != Some(self.app.refresh.generation)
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
    use crate::app::tests::unopened_settings;
    use crate::app::{App, Effect, Input, Message, RenderMetrics, RepositoryMessage, View};
    use crate::repository::{Command, Completion, RefreshScope, RepositoryError, RevertStatus};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use rootcause::Report;
    use std::time::{Duration, Instant};

    #[test]
    fn refused_watch_refresh_retries_on_tick_without_repeating_the_files_load_while_full() {
        let now = Instant::now();
        let send = |app: &mut App, message, seconds, slots| {
            app.update(
                message,
                now.checked_add(Duration::from_secs(seconds)).unwrap(),
                slots,
                RenderMetrics::default(),
            )
        };
        let completed = |reply| Message::Repository(RepositoryMessage::Completed(reply));
        let status = |generation| {
            completed(Completion::Status {
                generation,
                head: "main".into(),
                tracking: String::new(),
                unstaged: Vec::new(),
                staged: Vec::new(),
                revert: RevertStatus::None,
            })
        };
        for status_in_flight in [false, true] {
            let mut app = App::new(unopened_settings(), View::History, now);
            send(&mut app, Message::Start, 0, 3);
            if !status_in_flight {
                send(&mut app, status(1), 0, 3);
            }
            send(
                &mut app,
                Message::Input(Input::Key(KeyEvent::new(
                    KeyCode::Char('3'),
                    KeyModifiers::NONE,
                ))),
                0,
                3,
            );
            assert_eq!(app.view, View::Files);

            let watched = send(
                &mut app,
                Message::Repository(RepositoryMessage::Changed(RefreshScope::Status)),
                1,
                0,
            );
            let refused = if status_in_flight {
                assert!(watched.effects.is_empty());
                send(&mut app, status(1), 1, 0)
            } else {
                watched
            };
            assert!(matches!(refused.effects.as_slice(), [Effect::Files(_)]));
            assert_eq!(app.refresh.generation, 1);
            assert!(!app.refresh.status_in_flight);

            // The outstanding branches read is still applicable and doesn't drain the intent.
            let branches = send(
                &mut app,
                completed(Completion::Branches {
                    generation: 1,
                    entries: Err(Report::new(RepositoryError::Operation(
                        "branch fixture error",
                    ))),
                }),
                2,
                1,
            );
            assert!(branches.changed);
            assert!(branches.effects.is_empty());
            for seconds in [2, 3] {
                let full = send(&mut app, Message::Tick, seconds, 0);
                assert!(!full.changed);
                assert!(full.effects.is_empty());
                assert_eq!(app.chrome.message(), Some("branch fixture error"));
            }

            let retry = send(&mut app, Message::Tick, 4, 1);
            assert!(retry.changed);
            assert!(matches!(
                retry.effects.as_slice(),
                [
                    Effect::Files(_),
                    Effect::Repository(Command::Refresh { generation: 2 })
                ]
            ));
            send(&mut app, status(2), 5, 1);
            assert!(!send(&mut app, Message::Tick, 59, 1).changed);

            // A watch retry doesn't move the existing 60-second polling deadline.
            let fallback = send(&mut app, Message::Tick, 60, 1);
            assert!(matches!(
                fallback.effects.as_slice(),
                [
                    Effect::Files(_),
                    Effect::Repository(Command::Refresh { generation: 3 })
                ]
            ));
        }
    }
}
