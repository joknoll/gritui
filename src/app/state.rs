use std::{path::PathBuf, time::Instant};

use crate::{
    app::{
        Effect, RefreshScope, View,
        chrome::ChromeState,
        diff::DiffState,
        files,
        history::{self, HistoryState},
        notes::NotesState,
        operations::OperationsState,
        review::Review,
        status::StatusState,
    },
    config::clamp_status_pane,
};

#[derive(Clone, Copy)]
pub(crate) struct RenderMetrics {
    pub(in crate::app) history_commit_viewport: (usize, usize),
    pub(in crate::app) help_max_scroll: u16,
    pub(in crate::app) help_page_height: u16,
    pub(in crate::app) history_tree_height: Option<usize>,
    pub(in crate::app) unstaged_height: Option<usize>,
    pub(in crate::app) staged_height: Option<usize>,
}

impl Default for RenderMetrics {
    fn default() -> Self {
        Self {
            history_commit_viewport: (0, 0),
            help_max_scroll: 0,
            help_page_height: 1,
            history_tree_height: None,
            unstaged_height: None,
            staged_height: None,
        }
    }
}

#[derive(Default)]
pub(crate) struct RenderState {
    pub(crate) metrics: RenderMetrics,
    pub(in crate::app) history_commit_layout: Option<history::CommitLayout>,
    pub(crate) unix_seconds: u64,
}

/// Settings fixed for the session: where the repository is and which external commands to run.
pub(crate) struct Settings {
    pub(crate) root: PathBuf,
    pub(crate) clipboard: String,
    pub(crate) editor: Option<String>,
    pub(crate) status_pane_percent: u16,
}

/// Repository refresh bookkeeping; the generation retires replies to older refreshes.
pub(in crate::app) struct RefreshState {
    pub(in crate::app) generation: u64,
    pub(in crate::app) last_fallback: Instant,
    pub(in crate::app) pending: RefreshScope,
    pub(in crate::app) status_in_flight: bool,
}

/// What one `update` call receives from the runtime and the effects it hands back.
pub(in crate::app) struct UpdateContext {
    pub(in crate::app) now: Instant,
    pub(in crate::app) repository_slots: usize,
    pub(in crate::app) metrics: RenderMetrics,
    pub(in crate::app) effects: Vec<Effect>,
}

pub(crate) struct App {
    pub(crate) view: View,
    pub(crate) quit: bool,
    pub(crate) settings: Settings,
    pub(in crate::app) context: UpdateContext,
    pub(in crate::app) refresh: RefreshState,
    pub(in crate::app) chrome: ChromeState,
    pub(in crate::app) status: StatusState,
    pub(in crate::app) diff: DiffState,
    pub(in crate::app) history: HistoryState,
    pub(in crate::app) files: files::State,
    pub(in crate::app) review: Review,
    pub(in crate::app) notes: NotesState,
    pub(in crate::app) operations: OperationsState,
}

impl App {
    pub(crate) fn new(settings: Settings, view: View, now: Instant) -> Self {
        Self {
            view,
            quit: false,
            settings: Settings {
                status_pane_percent: clamp_status_pane(settings.status_pane_percent),
                ..settings
            },
            context: UpdateContext {
                now,
                repository_slots: 0,
                metrics: RenderMetrics::default(),
                effects: Vec::new(),
            },
            refresh: RefreshState {
                generation: 0,
                last_fallback: now,
                pending: RefreshScope::None,
                status_in_flight: false,
            },
            chrome: ChromeState::default(),
            status: StatusState::default(),
            diff: DiffState::default(),
            history: HistoryState::default(),
            files: files::State::new(),
            review: Review::default(),
            notes: NotesState::default(),
            operations: OperationsState::default(),
        }
    }
}
