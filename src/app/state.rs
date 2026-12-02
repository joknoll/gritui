use std::{path::PathBuf, time::Instant};

use crate::{
    app::{
        Effect, RefreshScope, View,
        diff::HunkDirection,
        files, history,
        notes::{NoteChooser, NoteEditor},
        operations::{CommitEditor, Confirmation, OperationState},
        review::{self, Review},
        status,
    },
    highlight::StyledSpan,
    repository::{DiffKey, DiscardApproval, FileDiff, RevertStatus, StageSnapshot},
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

#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent selectors and modal switches do not encode one lifecycle"
)]
pub(crate) struct App {
    pub(in crate::app) status: status::StatusState,
    pub(in crate::app) history: history::HistoryState,
    pub(in crate::app) root: PathBuf,
    pub(in crate::app) clipboard: String,
    pub(in crate::app) external_editor: Option<String>,
    pub view: View,
    pub status_pane_percent: u16,
    pub quit: bool,
    pub(in crate::app) effects: Vec<Effect>,
    pub(in crate::app) repository_slots: usize,
    pub(in crate::app) now: Instant,
    pub(in crate::app) files: files::State,
    pub(in crate::app) generation: u64,
    pub(in crate::app) last_fallback_refresh: Instant,
    pub(in crate::app) pending_refresh: RefreshScope,
    pub(in crate::app) status_refresh_in_flight: bool,
    pub(in crate::app) metrics: RenderMetrics,
    pub(in crate::app) diff_selected: usize,
    pub(in crate::app) diff_horizontal: u16,
    pub(in crate::app) diff_staged: bool,
    pub(in crate::app) diff_key: Option<DiffKey>,
    pub(in crate::app) discard_approval: Option<DiscardApproval>,
    pub(in crate::app) diff: Option<FileDiff>,
    pub(in crate::app) stage_snapshot: Option<(u64, StageSnapshot)>,
    pub(in crate::app) syntax: Vec<Vec<StyledSpan>>,
    pub(in crate::app) emphasis: Vec<Vec<(usize, usize)>>,
    pub(in crate::app) diff_max_width: usize,
    pub(in crate::app) busy: bool,
    pub(in crate::app) grit_revert: RevertStatus,
    pub(in crate::app) grit_revert_request: bool,
    pub(in crate::app) message: Option<String>,
    pub(in crate::app) help_open: bool,
    pub(in crate::app) help_scroll: u16,
    pub(in crate::app) editor: Option<CommitEditor>,
    pub(in crate::app) commit_editor_hidden: bool,
    pub(in crate::app) confirmation: Option<Confirmation>,
    pub(in crate::app) operation: Option<OperationState>,
    pub(in crate::app) review: Review,
    pub(in crate::app) note_editor: Option<NoteEditor>,
    pub(in crate::app) note_chooser: Option<NoteChooser>,
    pub(in crate::app) pending_note_delete: bool,
    pub(in crate::app) pending_note_navigation: Option<HunkDirection>,
    pub(in crate::app) preview_prefix: Option<review::Prefix>,
    pub(in crate::app) active_note: Option<u64>,
    pub(in crate::app) visual_anchor: Option<usize>,
    pub(in crate::app) diff_fullscreen: bool,
    pub(in crate::app) discard_confirmation: bool,
    pub(in crate::app) pending_g: bool,
}

impl App {
    pub fn new(
        root: PathBuf,
        view: View,
        status_pane_percent: u16,
        editor: Option<String>,
        clipboard: Option<String>,
        now: Instant,
    ) -> Self {
        Self {
            files: files::State::new(),
            root,
            clipboard: clipboard.unwrap_or_else(|| "wl-copy".into()),
            external_editor: editor,
            view,
            status_pane_percent: status_pane_percent.clamp(20, 45),
            quit: false,
            history: history::HistoryState::default(),
            status: status::StatusState::default(),
            effects: Vec::new(),
            repository_slots: 0,
            now,
            generation: 0,
            last_fallback_refresh: now,
            pending_refresh: RefreshScope::None,
            status_refresh_in_flight: false,
            metrics: RenderMetrics::default(),
            diff_selected: 0,
            diff_horizontal: 0,
            diff_staged: false,
            diff_key: None,
            discard_approval: None,
            diff: None,
            stage_snapshot: None,
            syntax: Vec::new(),
            emphasis: Vec::new(),
            diff_max_width: 0,
            busy: false,
            grit_revert: RevertStatus::None,
            grit_revert_request: false,
            message: None,
            help_open: false,
            help_scroll: 0,
            editor: None,
            commit_editor_hidden: false,
            confirmation: None,
            operation: None,
            review: Review::default(),
            note_editor: None,
            note_chooser: None,
            pending_note_delete: false,
            pending_note_navigation: None,
            preview_prefix: None,
            active_note: None,
            visual_anchor: None,
            diff_fullscreen: false,
            discard_confirmation: false,
            pending_g: false,
        }
    }
}
