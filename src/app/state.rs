use std::{path::PathBuf, time::Instant};

use crate::{
    app::{
        View, chrome::ChromeState, diff::DiffState, files, history::HistoryState,
        input::Foreground, notes::NotesState, operations::OperationsState, refresh::RefreshState,
        review::Review, status::StatusState,
    },
    config::clamp_status_pane,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::app) struct PagerBounds {
    pub(in crate::app) maximum: u16,
    pub(in crate::app) page_height: u16,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct RenderMetrics {
    pub(in crate::app) history_commit_viewport: (usize, usize),
    pub(in crate::app) help: Option<PagerBounds>,
    pub(in crate::app) operation_log: Option<PagerBounds>,
    pub(in crate::app) history_tree_height: Option<usize>,
    pub(in crate::app) unstaged_height: Option<usize>,
    pub(in crate::app) staged_height: Option<usize>,
}

/// Settings fixed for the session: where the repository is and which external commands to run.
pub(crate) struct Settings {
    pub(crate) root: PathBuf,
    pub(crate) clipboard: String,
    pub(crate) editor: Option<String>,
    pub(crate) status_pane_percent: u16,
}

pub(crate) struct App {
    pub(crate) view: View,
    pub(crate) quit: bool,
    pub(crate) settings: Settings,
    pub(in crate::app) refresh: RefreshState,
    pub(in crate::app) chrome: ChromeState,
    pub(in crate::app) foreground: Foreground,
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
            refresh: RefreshState::new(now),
            chrome: ChromeState::default(),
            foreground: Foreground::None,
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
