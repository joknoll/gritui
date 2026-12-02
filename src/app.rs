use crate::path_tree::MoveSelection;

use crate::highlight::StyledSpan;
#[cfg(test)]
use crossterm::event::Event;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[cfg(test)]
use crate::repository::{Completion, DiffLinePosition};
use crate::{
    history_graph::{self, Row as HistoryGraphRow},
    repository::{
        BranchEntry, Command, CommitKind, DiffKey, DiffLine, DiffLineType, FileDiff, HistoryCursor,
        HistoryEntry, HistoryPage, Mutation, OperationKind, StatusItemType,
    },
    watcher::RefreshScope,
};

mod chrome;
mod diff;
mod files;
mod history;
use history::PageLoad;
mod notes;
mod operations;
pub(crate) mod review;
mod status;
#[cfg(test)]
mod tests;
mod update;
mod view;
pub use chrome::View;
use diff::{DiffRow, syntax_style};
use notes::{
    DiffProjection, NoteChooser, NoteEditor, note_editor_cursor_row, note_editor_lines, note_lines,
};
use operations::{CommitEditor, ConfirmAction, Confirmation, OperationState};
pub(crate) use review::Draft;
use review::{Anchor, Review, Side, Target};
use update::EditTarget;
pub(crate) use update::{
    Effect, ExternalReply, Highlighted, Input, Message, RepositoryMessage, SyntaxJob, SyntaxTarget,
};

const OPERATION_OUTPUT_LIMIT: usize = 1024 * 1024;
const FALLBACK_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Focus {
    #[default]
    Unstaged,
    Staged,
    Diff,
}

#[derive(Clone, Copy)]
enum HunkDirection {
    Previous,
    Next,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum HistoryFocus {
    #[default]
    Files,
    Diff,
    Commit,
}

#[derive(Clone)]
enum HistoryInputKind {
    Search,
    BranchSearch,
    CreateBranch { target: String },
    RenameBranch { reference: String },
}

struct HistoryInput {
    title: &'static str,
    value: String,
    kind: HistoryInputKind,
}

#[derive(Clone, Copy)]
enum HistoryAction {
    Reword,
    Revert,
    Undo,
    Uncommit,
    SoftReset,
    MixedReset,
}

#[derive(Clone, Copy)]
pub(crate) struct RenderMetrics {
    history_commit_viewport: (usize, usize),
    help_max_scroll: u16,
    help_page_height: u16,
    history_tree_height: Option<usize>,
    unstaged_height: Option<usize>,
    staged_height: Option<usize>,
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
    history_commit_layout: Option<history::CommitLayout>,
    pub(crate) unix_seconds: u64,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent selectors and modal switches do not encode one lifecycle"
)]
pub struct App {
    status: status::StatusState,
    history: history::HistoryState,
    root: PathBuf,
    clipboard: String,
    external_editor: Option<String>,
    pub view: View,
    pub status_pane_percent: u16,
    pub quit: bool,
    effects: Vec<Effect>,
    repository_slots: usize,
    now: Instant,
    files: files::State,
    generation: u64,
    last_fallback_refresh: Instant,
    pending_refresh: RefreshScope,
    status_refresh_in_flight: bool,
    metrics: RenderMetrics,
    diff_selected: usize,
    diff_horizontal: u16,
    diff_staged: bool,
    diff_key: Option<DiffKey>,
    discard_approval: Option<crate::repository::DiscardApproval>,
    diff: Option<FileDiff>,
    stage_snapshot: Option<(u64, crate::repository::StageSnapshot)>,
    syntax: Vec<Vec<StyledSpan>>,
    emphasis: Vec<Vec<(usize, usize)>>,
    diff_max_width: usize,
    busy: bool,
    grit_revert: crate::repository::RevertStatus,
    grit_revert_request: bool,
    message: Option<String>,
    help_open: bool,
    help_scroll: u16,
    editor: Option<CommitEditor>,
    commit_editor_hidden: bool,
    confirmation: Option<Confirmation>,
    operation: Option<OperationState>,
    review: Review,
    note_editor: Option<NoteEditor>,
    note_chooser: Option<NoteChooser>,
    pending_note_delete: bool,
    pending_note_navigation: Option<HunkDirection>,
    preview_prefix: Option<review::Prefix>,
    active_note: Option<u64>,
    visual_anchor: Option<usize>,
    diff_fullscreen: bool,
    discard_confirmation: bool,
    pending_g: bool,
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
            grit_revert: crate::repository::RevertStatus::None,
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

fn path_label(path: &[u8]) -> std::borrow::Cow<'_, str> {
    use grit_lib::repo_relpath::{display, storage_string};
    std::str::from_utf8(path).map_or_else(
        |_| std::borrow::Cow::Owned(display(&storage_string(path), true)),
        std::borrow::Cow::Borrowed,
    )
}

fn viewport_start(selected: usize, len: usize, height: usize) -> usize {
    if height == 0 || len <= height {
        0
    } else {
        selected.saturating_sub(height / 2).min(len - height)
    }
}

fn status_color(status: StatusItemType) -> Color {
    match status {
        StatusItemType::New => Color::Green,
        StatusItemType::Modified => Color::Yellow,
        StatusItemType::Deleted => Color::Red,
        StatusItemType::Renamed | StatusItemType::Typechange => Color::Cyan,
        StatusItemType::Conflicted => Color::Magenta,
    }
}

fn status_marker(status: StatusItemType) -> &'static str {
    match status {
        StatusItemType::New => "A",
        StatusItemType::Modified => "M",
        StatusItemType::Deleted => "D",
        StatusItemType::Renamed => "R",
        StatusItemType::Typechange => "T",
        StatusItemType::Conflicted => "U",
    }
}

fn source_line(index: usize) -> u32 {
    u32::try_from(index.saturating_add(1)).unwrap_or(u32::MAX)
}

fn centered(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let [vertical] = Layout::vertical([Constraint::Percentage(percent_y)])
        .flex(ratatui::layout::Flex::Center)
        .areas(area);
    let [horizontal] = Layout::horizontal([Constraint::Percentage(percent_x)])
        .flex(ratatui::layout::Flex::Center)
        .areas(vertical);
    horizontal
}

fn centered_size(area: Rect, width: u16, height: u16) -> Rect {
    let [vertical] = Layout::vertical([Constraint::Length(height.min(area.height))])
        .flex(ratatui::layout::Flex::Center)
        .areas(area);
    let [horizontal] = Layout::horizontal([Constraint::Length(width.min(area.width))])
        .flex(ratatui::layout::Flex::Center)
        .areas(vertical);
    horizontal
}

fn format_commit_date(seconds: i64, offset_minutes: i32) -> String {
    let local_seconds = seconds.saturating_add(i64::from(offset_minutes) * 60);
    let days = local_seconds.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}
