//! Status refreshes: the generation that retires obsolete replies, coalesced external
//! changes, the fallback timer, and what a finished refresh reloads in each view.
use std::time::{Duration, Instant};

use grit_lib::repo_relpath::storage_bytes;
use rootcause::Report;

use crate::app::{App, View, history::PageLoad};
use crate::paths::Expansion;
use crate::report::error_summary;
use crate::repository::{Command, REVERT_IN_PROGRESS, RepositoryError, RevertStatus, StatusItem};

const FALLBACK_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

/// How much of the repository changed. Merging keeps the larger scope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd)]
pub(crate) enum RefreshScope {
    #[default]
    None,
    Status,
    History,
}

impl RefreshScope {
    pub(crate) fn merge(&mut self, other: Self) {
        if other > *self {
            *self = other;
        }
    }
}

/// Repository refresh bookkeeping; the generation retires replies to older refreshes.
pub(in crate::app) struct RefreshState {
    pub(in crate::app) generation: u64,
    pub(in crate::app) last_fallback: Instant,
    pub(in crate::app) pending: RefreshScope,
    pub(in crate::app) status_in_flight: bool,
}

impl RefreshState {
    pub(in crate::app) fn new(now: Instant) -> Self {
        Self {
            generation: 0,
            last_fallback: now,
            pending: RefreshScope::None,
            status_in_flight: false,
        }
    }
}

impl App {
    pub(in crate::app) fn reload(&mut self) {
        if !self.request_status_refresh() {
            return;
        }
        self.refresh.last_fallback = self.context.now;
        self.diff.file = None;
        self.diff.key = None;
        self.diff.discard_approval = None;
    }

    /// Queues a status refresh under the next generation. Only an accepted refresh publishes
    /// that generation; a full queue keeps the current one, so its reply still completes it.
    pub(in crate::app) fn request_status_refresh(&mut self) -> bool {
        if self.view == View::Files {
            self.reload_files();
        }
        let generation = self.refresh.generation.wrapping_add(1);
        if self
            .queue_repository(Command::Refresh { generation })
            .is_err()
        {
            return false;
        }
        self.refresh.generation = generation;
        self.refresh.status_in_flight = true;
        // A page still loading belongs to the previous generation; its reply is dropped.
        if self.history.page == PageLoad::Loading {
            self.history.page = PageLoad::Idle;
        }
        true
    }

    pub(in crate::app) fn schedule_external_refresh(&mut self, refresh: RefreshScope) {
        self.refresh.pending.merge(refresh);
        self.flush_external_refresh();
    }

    pub(in crate::app) fn flush_external_refresh(&mut self) {
        if self.refresh.status_in_flight || matches!(self.refresh.pending, RefreshScope::None) {
            return;
        }
        let refresh = std::mem::take(&mut self.refresh.pending);
        let refresh_history = matches!(refresh, RefreshScope::History)
            && (self.view == View::History || !self.history.entries.is_empty());
        if self.request_status_refresh() {
            if refresh_history {
                self.request_history();
            }
            // The refresh advances the generation and can obsolete a branch
            // list already requested by the checkout completion.
            if self.history.branches_open {
                self.request_branches();
            }
        } else {
            self.refresh.pending.merge(refresh);
        }
    }

    pub(in crate::app) fn tick(&mut self) -> bool {
        let operation_active = self.operations.running();
        let fallback_due = self.context.now.duration_since(self.refresh.last_fallback)
            >= FALLBACK_REFRESH_INTERVAL;
        if fallback_due {
            self.refresh.last_fallback = self.context.now;
            self.schedule_external_refresh(RefreshScope::History);
        }
        operation_active || fallback_due
    }

    /// Installs the current refresh's Status rows, then reloads what the shown view needs.
    pub(in crate::app) fn complete_refresh(
        &mut self,
        generation: u64,
        unstaged: Vec<StatusItem>,
        staged: Vec<StatusItem>,
        renames: &[(String, String)],
        revert: RevertStatus,
    ) -> bool {
        if generation != self.refresh.generation {
            return false;
        }
        self.review.reconcile_renames(renames);
        let entries = |items: Vec<StatusItem>| {
            items
                .into_iter()
                .map(|item| (storage_bytes(&item.path).into_owned(), item.status))
        };
        self.status
            .unstaged_tree
            .replace(entries(unstaged), Expansion::Expanded);
        self.status
            .staged_tree
            .replace(entries(staged), Expansion::Expanded);
        self.operations.revert = revert;
        if revert != RevertStatus::InProgress
            && self.chrome.message.as_deref() == Some(REVERT_IN_PROGRESS)
        {
            self.chrome.message = None;
        }
        self.refresh.status_in_flight = false;
        match self.view {
            View::Status => self.request_selected_diff(),
            View::History if self.history.detail => {
                self.request_history_diff();
            }
            _ => {}
        }
        self.flush_external_refresh();
        if self.view == View::History && self.history.generation != Some(self.refresh.generation) {
            self.request_history();
        }
        true
    }

    pub(in crate::app) fn fail_refresh(
        &mut self,
        generation: u64,
        error: &Report<RepositoryError>,
    ) -> bool {
        if generation != self.refresh.generation {
            return false;
        }
        self.refresh.status_in_flight = false;
        self.chrome.message = Some(error_summary(error));
        self.flush_external_refresh();
        true
    }
}
