//! Status refreshes: the generation that retires obsolete replies, coalesced external
//! changes, the fallback timer, and what a finished refresh reloads in each view.
use std::time::{Duration, Instant};

use crate::repository::path::storage_bytes;
use rootcause::Report;

use crate::app::{View, diff::DiffPreview, history::PageLoad, update::Reducer};
use crate::paths::Expansion;
use crate::report::error_summary;
use crate::repository::{Command, REVERT_IN_PROGRESS, RepositoryError, RevertStatus, StatusItem};

const FALLBACK_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

pub(crate) use crate::repository::RefreshScope;

/// Repository refresh bookkeeping; the generation retires replies to older refreshes.
pub(in crate::app) struct RefreshState {
    pub(in crate::app) generation: u64,
    pub(in crate::app) last_fallback: Instant,
    pub(in crate::app) pending: RefreshScope,
    pub(in crate::app) status_in_flight: bool,
}

impl RefreshState {
    pub(in crate::app) const fn new(now: Instant) -> Self {
        Self {
            generation: 0,
            last_fallback: now,
            pending: RefreshScope::None,
            status_in_flight: false,
        }
    }
}

impl Reducer<'_> {
    pub(in crate::app) fn reload(&mut self) {
        if !self.request_status_refresh() {
            return;
        }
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
        self.app.refresh.pending.merge(refresh);
        self.flush_external_refresh();
    }

    pub(in crate::app) fn flush_external_refresh(&mut self) {
        if self.app.refresh.status_in_flight
            || matches!(self.app.refresh.pending, RefreshScope::None)
        {
            return;
        }
        let refresh = std::mem::take(&mut self.app.refresh.pending);
        let refresh_history = matches!(refresh, RefreshScope::History)
            && (self.app.view == View::History || !self.app.history.entries.is_empty());
        if self.request_status_refresh() {
            if refresh_history {
                self.request_history();
            }
            // The refresh advances the generation and can obsolete a branch
            // list already requested by the checkout completion.
            if self.app.history.branches.open {
                self.request_branches();
            }
        } else {
            self.app.refresh.pending.merge(refresh);
        }
    }

    pub(in crate::app) fn tick(&mut self) -> bool {
        let operation_active = self.app.operations.running();
        let fallback_due =
            self.now.duration_since(self.app.refresh.last_fallback) >= FALLBACK_REFRESH_INTERVAL;
        if fallback_due {
            self.app.refresh.last_fallback = self.now;
            self.schedule_external_refresh(RefreshScope::History);
        }
        self.app.reveal_confirmation() || operation_active || fallback_due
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
            && self.app.chrome.message.as_deref() == Some(REVERT_IN_PROGRESS)
        {
            self.app.chrome.message = None;
        }
        self.app.refresh.status_in_flight = false;
        match self.app.view {
            View::Status => self.request_selected_diff(),
            View::History if self.app.history.detail.open => {
                self.request_history_diff();
            }
            View::History | View::Files => {}
        }
        self.flush_external_refresh();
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
        self.app.chrome.message = Some(error_summary(error));
        self.flush_external_refresh();
        true
    }
}
