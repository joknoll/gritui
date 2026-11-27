use crate::file_tree::{FileTree, MoveSelection};
use asyncgit::{
    FileDiff, StatusItem, StatusItemType,
    sync::diff::{DiffLinePosition, DiffLineType},
};
#[cfg(test)]
use crossterm::event::{Event, KeyEventKind};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use serde::{Deserialize, Serialize};
use similar::{ChangeTag, TextDiff};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tuigit_highlight::{StyledSpan, SyntaxStyle};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::{
    history_graph::{self, Row as HistoryGraphRow},
    repository::{
        BranchEntry, Command, CommitKind, Completion, DiffKey, HistoryCursor, HistoryEntry,
        HistoryPage, Mutation, OperationKind, SyntaxTarget,
    },
    review::{self, Anchor, Review, Side, Target},
    watcher::{RefreshScope, RepositoryEvent},
};

#[path = "app/files/ui.rs"]
mod files_ui;
#[path = "app/history/ui.rs"]
mod history_ui;
#[path = "app/notes/ui.rs"]
mod note_ui;
use note_ui::{DiffProjection, NoteAction, NoteChooser};
#[path = "app/chrome.rs"]
mod chrome;
#[path = "app/review/selection.rs"]
mod selection;

const OPERATION_OUTPUT_LIMIT: usize = 1024 * 1024;
const FALLBACK_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

struct OperationState {
    kind: OperationKind,
    started: Instant,
    output: Vec<u8>,
    drawer_open: bool,
    scroll: u16,
    active: bool,
    ansi_escape: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum View {
    #[default]
    Status,
    History,
    Files,
    Worktrees,
}

impl View {
    const ALL: [Self; 3] = [Self::Status, Self::History, Self::Files];

    pub(crate) fn available(self) -> Self {
        if self == Self::Worktrees {
            Self::Status
        } else {
            self
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Status => "Status",
            Self::History => "History",
            Self::Files => "Files",
            Self::Worktrees => "Worktrees",
        }
    }

    fn number(self) -> char {
        match self {
            Self::Status => '1',
            Self::History => '2',
            Self::Files => '3',
            Self::Worktrees => '4',
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Unstaged,
    Staged,
    Diff,
}

#[derive(Clone, Copy)]
enum HunkDirection {
    Previous,
    Next,
}

struct CommitEditor {
    kind: CommitKind,
    message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HistoryFocus {
    Files,
    Diff,
    Commit,
}

struct Confirmation {
    title: &'static str,
    prompt: String,
    action: ConfirmAction,
}

enum ConfirmAction {
    Mutation(Mutation),
    AbortRevert,
    PrepareRevert(String),
    CreateBranch { name: String, target: String },
}

struct NoteEditor {
    id: Option<u64>,
    target: Target,
    anchor: Option<Anchor>,
    text: String,
    cursor: usize,
    original: String,
    error: Option<String>,
    discard_confirmation: bool,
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

pub(crate) enum Message {
    Start,
    Input(Input),
    Repository(RepositoryMessage),
    Files(crate::files::Completion),
    External(ExternalReply),
    Tick,
}

pub(crate) enum Input {
    Key(KeyEvent),
    Paste(String),
    Resize,
}

pub(crate) enum RepositoryMessage {
    Completed(Completion),
    Changed(RepositoryEvent),
}

pub(crate) enum Effect {
    Repository(Command),
    Files(crate::files::Request),
    EditText {
        command: String,
        text: String,
        target: EditTarget,
    },
    EditWorktree {
        path: PathBuf,
        relative: String,
        line: Option<u32>,
    },
    CopyReview {
        command: String,
        text: String,
        draft: review::Draft,
    },
}

pub(crate) enum EditTarget {
    Note,
    Commit {
        id: String,
        previous_message: String,
    },
}

pub(crate) enum ExternalReply {
    Edited {
        target: EditTarget,
        result: crate::runtime::RuntimeResult<String>,
    },
    WorktreeEdited(crate::runtime::RuntimeResult<()>),
    ReviewCopied {
        draft: review::Draft,
        result: crate::runtime::RuntimeResult<()>,
    },
}

pub(crate) struct Update {
    pub(crate) changed: bool,
    pub(crate) effects: Vec<Effect>,
}

#[derive(Clone, Copy)]
pub(crate) struct RenderMetrics {
    history_commit_viewport: (usize, usize),
    help_max_scroll: u16,
    help_page_height: u16,
    history_tree_height: Option<usize>,
    files_tree_height: Option<usize>,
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
            files_tree_height: None,
            unstaged_height: None,
            staged_height: None,
        }
    }
}

#[derive(Default)]
pub(crate) struct RenderState {
    pub(crate) metrics: RenderMetrics,
    history_commit_layout: Option<history_ui::CommitLayout>,
    pub(crate) unix_seconds: u64,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent selectors and modal switches do not encode one lifecycle"
)]
pub struct App {
    root: PathBuf,
    clipboard: String,
    external_editor: Option<String>,
    pub view: View,
    pub status_pane_percent: u16,
    pub quit: bool,
    effects: Vec<Effect>,
    repository_slots: usize,
    now: Instant,
    files: crate::files::State,
    generation: u64,
    last_fallback_refresh: Instant,
    pending_refresh: RefreshScope,
    status_refresh_in_flight: bool,
    unstaged: Vec<StatusItem>,
    staged: Vec<StatusItem>,
    unstaged_tree: FileTree,
    staged_tree: FileTree,
    history: Vec<HistoryEntry>,
    history_graph: Vec<HistoryGraphRow>,
    history_selected: usize,
    history_reword_index: Option<usize>,
    history_loading: bool,
    history_generation: Option<u64>,
    history_cursor: Option<HistoryCursor>,
    history_exhausted: bool,
    history_restore: Option<String>,
    history_lanes: history_graph::Graph,
    history_tree: FileTree,
    history_detail: bool,
    history_focus: HistoryFocus,
    history_diff: Option<(String, String)>,
    history_diff_request: Option<(u64, String, String)>,
    history_detail_id: Option<String>,
    history_commit_scroll: usize,
    metrics: RenderMetrics,
    history_branches: bool,
    branches: Vec<BranchEntry>,
    branch_selected: usize,
    history_input: Option<HistoryInput>,
    history_query: String,
    branch_query: String,
    history_matches: Vec<String>,
    history_match: usize,
    history_actions: Option<(Vec<HistoryAction>, usize)>,
    diff_selected: usize,
    diff_horizontal: u16,
    focus: Focus,
    diff_staged: bool,
    diff_key: Option<DiffKey>,
    diff: Option<FileDiff>,
    syntax: Vec<Vec<StyledSpan>>,
    emphasis: Vec<Vec<(usize, usize)>>,
    diff_max_width: usize,
    busy: bool,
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
    preview_prefix: Option<selection::Prefix>,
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
        let view = view.available();
        Self {
            files: crate::files::State::new(),
            root,
            clipboard: clipboard.unwrap_or_else(|| "wl-copy".into()),
            external_editor: editor,
            view,
            status_pane_percent: status_pane_percent.clamp(20, 45),
            quit: false,
            effects: Vec::new(),
            repository_slots: 0,
            now,
            generation: 0,
            last_fallback_refresh: now,
            pending_refresh: RefreshScope::None,
            status_refresh_in_flight: false,
            unstaged: Vec::new(),
            staged: Vec::new(),
            unstaged_tree: FileTree::default(),
            staged_tree: FileTree::default(),
            history: Vec::new(),
            history_graph: Vec::new(),
            history_selected: 0,
            history_reword_index: None,
            history_loading: false,
            history_generation: None,
            history_cursor: None,
            history_exhausted: false,
            history_restore: None,
            history_lanes: history_graph::Graph::default(),
            history_tree: FileTree::default(),
            history_detail: false,
            history_focus: HistoryFocus::Files,
            history_diff: None,
            history_diff_request: None,
            history_detail_id: None,
            history_commit_scroll: 0,
            metrics: RenderMetrics::default(),
            history_branches: false,
            branches: Vec::new(),
            branch_selected: 0,
            history_input: None,
            history_query: String::new(),
            branch_query: String::new(),
            history_matches: Vec::new(),
            history_match: 0,
            history_actions: None,
            diff_selected: 0,
            diff_horizontal: 0,
            focus: Focus::Unstaged,
            diff_staged: false,
            diff_key: None,
            diff: None,
            syntax: Vec::new(),
            emphasis: Vec::new(),
            diff_max_width: 0,
            busy: false,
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

    pub(crate) fn update(
        &mut self,
        message: Message,
        now: Instant,
        repository_slots: usize,
        metrics: RenderMetrics,
    ) -> Update {
        self.now = now;
        self.metrics = metrics;
        self.history_tree.window_height = metrics.history_tree_height;
        self.files.tree.window_height = metrics.files_tree_height;
        self.unstaged_tree.window_height = metrics.unstaged_height;
        self.staged_tree.window_height = metrics.staged_height;
        self.repository_slots = repository_slots;
        let changed = match message {
            Message::Start => {
                self.refresh();
                if self.view == View::History {
                    self.request_history();
                    self.request_branches();
                }
                true
            }
            Message::Input(input) => match input {
                Input::Key(key) => {
                    let dismissed = self.message.take().is_some();
                    self.handle_key(key) || dismissed
                }
                Input::Paste(text) => self.handle_paste(&text),
                Input::Resize => true,
            },
            Message::Repository(RepositoryMessage::Completed(reply)) => {
                self.complete(reply);
                true
            }
            Message::Repository(RepositoryMessage::Changed(event)) => {
                match event {
                    RepositoryEvent::Status => self.schedule_external_refresh(RefreshScope::Status),
                    RepositoryEvent::History => {
                        self.schedule_external_refresh(RefreshScope::History);
                    }
                    RepositoryEvent::Failure(message) => self.message = Some(message),
                }
                true
            }
            Message::Files(reply) => self.complete_files(reply),
            Message::External(reply) => {
                self.complete_external(reply);
                true
            }
            Message::Tick => self.tick(),
        };
        Update {
            changed,
            effects: self.take_effects(),
        }
    }

    fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    fn queue_repository(&mut self, command: Command) -> Result<(), ()> {
        if self.repository_slots == 0 {
            return Err(());
        }
        self.repository_slots -= 1;
        self.effects.push(Effect::Repository(command));
        Ok(())
    }

    fn reload_files(&mut self) {
        self.effects.push(Effect::Files(self.files.reload()));
    }

    fn complete(&mut self, completion: Completion) {
        match completion {
            Completion::Status {
                generation,
                unstaged,
                staged,
                renames,
            } if generation == self.generation => {
                self.review.reconcile_renames(&renames);
                let unstaged_paths = unstaged
                    .iter()
                    .map(|item| Path::new(&item.path))
                    .collect::<Vec<_>>();
                let staged_paths = staged
                    .iter()
                    .map(|item| Path::new(&item.path))
                    .collect::<Vec<_>>();
                let tree_result = self
                    .unstaged_tree
                    .update(&unstaged_paths)
                    .and_then(|()| self.staged_tree.update(&staged_paths));
                self.unstaged = unstaged;
                self.staged = staged;
                self.busy = false;
                self.status_refresh_in_flight = false;
                if let Err(error) = tree_result {
                    self.message = Some(format!("failed to build status tree: {error}"));
                }
                match self.view {
                    View::Status => self.request_selected_diff(),
                    View::History if self.history_detail => {
                        self.request_history_diff();
                    }
                    _ => {}
                }
                self.flush_external_refresh();
                if self.view == View::History && self.history_generation != Some(self.generation) {
                    self.request_history();
                }
            }
            Completion::History {
                generation,
                cursor,
                page,
            } if generation == self.generation
                && self.history_generation == Some(generation)
                && self.history_loading
                && cursor == self.history_cursor =>
            {
                self.history_loading = false;
                match page {
                    Ok(page) => self.append_history_page(cursor, page),
                    Err(error) => self.message = Some(crate::repository::error_message(&error)),
                }
            }
            Completion::HistorySearch {
                generation,
                query,
                ids,
            } if generation == self.generation && query == self.history_query => match ids {
                Ok(ids) => {
                    self.history_matches = ids;
                    self.history_match = 0;
                    self.select_history_match();
                }
                Err(error) => self.message = Some(crate::repository::error_message(&error)),
            },
            Completion::Branches {
                generation,
                entries,
            } if generation == self.generation => match entries {
                Ok(entries) => {
                    let selected = self
                        .branches
                        .get(self.branch_selected)
                        .map(|branch| branch.reference.clone());
                    self.branches = entries;
                    self.branch_selected = selected
                        .and_then(|reference| {
                            self.branches
                                .iter()
                                .position(|branch| branch.reference == reference)
                        })
                        .unwrap_or(0)
                        .min(self.branches.len().saturating_sub(1));
                }
                Err(error) => self.message = Some(crate::repository::error_message(&error)),
            },
            Completion::Status { .. }
            | Completion::History { .. }
            | Completion::HistorySearch { .. }
            | Completion::Branches { .. } => {}
            Completion::RevertPrepared { result } => {
                self.busy = false;
                match result {
                    Ok(message) => {
                        self.editor = Some(CommitEditor {
                            kind: CommitKind::Revert,
                            message,
                        });
                    }
                    Err(error) => self.message = Some(crate::repository::error_message(&error)),
                }
            }
            Completion::FileHistoryDiff {
                generation,
                id,
                path,
                result,
            } => {
                self.complete_file_history_diff(generation, &id, &path, result);
            }
            Completion::HistoryDiff {
                generation,
                id,
                path,
                result,
            } => {
                let requested = self.history_diff_request.as_ref()
                    == Some(&(generation, id.clone(), path.clone()));
                if requested {
                    self.history_diff_request = None;
                }
                if requested
                    && self.view == View::History
                    && generation == self.generation
                    && self
                        .history
                        .get(self.history_selected)
                        .is_some_and(|entry| entry.id == id)
                    && self
                        .history_tree
                        .selected_file()
                        .is_some_and(|file| file.full_path_str() == path)
                {
                    match result {
                        Ok(diff) => {
                            self.emphasis = prepare_emphasis(&diff);
                            self.diff_max_width = diff
                                .hunks
                                .iter()
                                .flat_map(|hunk| &hunk.lines)
                                .map(|line| UnicodeWidthStr::width(line.content.as_ref()))
                                .max()
                                .unwrap_or(0);
                            self.diff = Some(diff);
                            self.syntax.clear();
                            self.diff_key = Some(DiffKey {
                                path: format!("{id}:{path}"),
                                staged: false,
                            });
                            self.history_diff = Some((id, path));
                        }
                        Err(error) => {
                            self.history_diff = None;
                            self.diff = None;
                            self.diff_key = None;
                            self.message = Some(crate::repository::error_message(&error));
                        }
                    }
                }
            }
            Completion::Diff {
                generation,
                key,
                diff,
            } => {
                if self.view == View::Status
                    && generation == self.generation
                    && self.selected_key().as_ref() == Some(&key)
                {
                    self.history_diff = None;
                    self.diff_key = Some(key.clone());
                    self.emphasis = prepare_emphasis(&diff);
                    self.diff_max_width = diff
                        .hunks
                        .iter()
                        .flat_map(|hunk| &hunk.lines)
                        .map(|line| UnicodeWidthStr::width(line.content.as_ref()))
                        .max()
                        .unwrap_or(0);
                    self.diff = Some(diff);
                    self.syntax.clear();
                    self.diff_selected = 0;
                    self.diff_horizontal = 0;
                    self.visual_anchor = None;
                    let anchors = self
                        .diff
                        .as_ref()
                        .into_iter()
                        .flat_map(|diff| diff.hunks.iter())
                        .flat_map(|hunk| hunk.lines.iter())
                        .filter_map(|line| {
                            let (side, number) = if line.line_type == DiffLineType::Delete {
                                (Side::Old, line.position.old_lineno)
                            } else {
                                (Side::New, line.position.new_lineno)
                            };
                            number.map(|number| (side, number, line.content.to_string()))
                        })
                        .collect::<Vec<_>>();
                    if anchors.is_empty() {
                        self.review.mark_content_unavailable(&key.path);
                    } else {
                        self.review.reconcile(&key.path, generation, &anchors);
                    }
                }
            }
            Completion::DiffSyntax { target, syntax } => match target {
                SyntaxTarget::Status { generation, key }
                    if self.view == View::Status
                        && generation == self.generation
                        && self.diff_key.as_ref() == Some(&key) =>
                {
                    self.syntax = syntax;
                }
                SyntaxTarget::History {
                    generation,
                    id,
                    path,
                } if self.view == View::History
                    && generation == self.generation
                    && self
                        .history_diff
                        .as_ref()
                        .is_some_and(|current| current.0 == id && current.1 == path) =>
                {
                    self.syntax = syntax;
                }
                SyntaxTarget::FileHistory {
                    generation,
                    id,
                    path,
                } if self.files.request.mode == crate::files::Mode::History
                    && generation == self.files.history_diff_revision
                    && self.files.path.as_deref() == Some(path.as_str())
                    && matches!(&self.files.content, crate::files::Content::History(entries)
                            if entries.get(self.files.history_selected).is_some_and(|entry| entry.id == id)) =>
                {
                    self.files.history_syntax = syntax;
                }
                _ => {}
            },
            Completion::DiffUnavailable {
                generation,
                key,
                error,
            } => {
                if self.view == View::Status
                    && generation == self.generation
                    && self.selected_key().as_ref() == Some(&key)
                {
                    self.review.mark_content_unavailable(&key.path);
                    self.diff = None;
                    self.syntax.clear();
                    self.message = Some(crate::repository::error_message(&error));
                }
            }
            Completion::PreparedCommit {
                kind,
                message,
                warning,
            } => {
                self.busy = false;
                if let Some(operation) = &mut self.operation
                    && operation.kind == OperationKind::Commit
                {
                    operation.active = false;
                }
                self.message = warning;
                self.commit_editor_hidden = false;
                self.editor = Some(CommitEditor { kind, message });
            }
            Completion::PrepareCommitFailed(error) => {
                let message = crate::repository::error_message(&error);
                self.busy = false;
                self.commit_editor_hidden = false;
                if let Some(operation) = &mut self.operation
                    && operation.kind == OperationKind::Commit
                {
                    operation.active = false;
                }
                self.append_operation_output(format!("{message}\n").as_bytes());
                self.message = Some(message);
            }
            Completion::RewordPrepared {
                id,
                message,
                result,
            } => {
                self.busy = false;
                match result {
                    Ok(()) => {
                        self.confirmation = Some(Confirmation {
                            title: "Rewrite history",
                            prompt:
                                "Dry run succeeded. Reword this commit and rewrite its descendants?"
                                    .into(),
                            action: ConfirmAction::Mutation(Mutation::Reword { id, message }),
                        });
                    }
                    Err(error) => self.message = Some(crate::repository::error_message(&error)),
                }
            }
            Completion::Mutation { result, reworded } => {
                self.busy = false;
                if result.is_ok()
                    && let Some(id) = reworded
                {
                    self.review.mark_commit_stale(&id);
                    self.history_restore = None;
                    self.history_reword_index = Some(self.history_selected);
                }
                self.message = result.err().as_ref().map(crate::repository::error_message);
                self.refresh();
                if self.view == View::History {
                    self.request_history();
                    self.request_branches();
                }
            }
            Completion::OperationOutput(output) => self.append_operation_output(&output),
            Completion::OperationFinished { kind, result } => {
                if kind == OperationKind::Commit {
                    self.commit_editor_hidden = false;
                }
                let refresh_history = kind == OperationKind::Commit && result.is_ok();
                self.busy = false;
                if let Some(operation) = &mut self.operation
                    && operation.kind == kind
                {
                    operation.active = false;
                    if let Err(error) = &result {
                        if kind != OperationKind::Commit {
                            operation.drawer_open = true;
                        }
                        self.message = Some(crate::repository::error_message(error));
                    }
                    if kind == OperationKind::Commit && result.is_ok() {
                        self.editor = None;
                    }
                }
                let summary = match result {
                    Ok(()) => format!("{} finished\n", kind.label()),
                    Err(error) => format!(
                        "{} failed: {}\n",
                        kind.label(),
                        crate::repository::error_message(&error)
                    ),
                };
                self.append_operation_output(summary.as_bytes());
                self.refresh();
                if refresh_history {
                    self.request_history();
                }
            }
            Completion::Failure(error) => {
                self.busy = false;
                self.status_refresh_in_flight = false;
                self.message = Some(crate::repository::error_message(&error));
                self.flush_external_refresh();
            }
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> bool {
        if self.confirmation.is_some() {
            return self.handle_confirmation_key(key);
        }
        if self.note_chooser.is_some() {
            return self.handle_note_chooser_key(key);
        }
        if self.history_input.is_some() {
            return self.handle_history_input_key(key);
        }
        if self.history_actions.is_some() {
            return self.handle_history_action_key(key);
        }
        if self.note_editor.is_some() {
            return self.handle_note_editor_key(key);
        }
        if self.editor.is_some() && !self.commit_editor_hidden && !self.help_open {
            return self.handle_editor_key(key);
        }
        if self.help_open {
            return self.handle_help_key(key);
        }
        if self.discard_confirmation {
            match key.code {
                KeyCode::Char('y') | KeyCode::Enter => self.quit = true,
                KeyCode::Char('n') | KeyCode::Esc => self.discard_confirmation = false,
                _ => return false,
            }
            return true;
        }
        if key.code == KeyCode::Char('?') {
            self.preview_prefix = None;
            self.pending_note_navigation = None;
            self.help_open = true;
            self.help_scroll = 0;
            return true;
        }
        if let Some(handled) = self.handle_preview_shortcut(key) {
            return handled;
        }
        if let Some(handled) = self.handle_note_shortcut(key) {
            return handled;
        }
        if key.code == KeyCode::Char('r') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.review.redo();
            return true;
        }
        if key.code == KeyCode::Char('O') {
            return self.operation.as_mut().is_some_and(|operation| {
                operation.drawer_open = !operation.drawer_open;
                true
            });
        }
        if matches!(key.code, KeyCode::Char('[' | ']'))
            && let Some(operation) = &mut self.operation
            && operation.drawer_open
        {
            operation.scroll = if key.code == KeyCode::Char('[') {
                operation.scroll.saturating_sub(1)
            } else {
                operation.scroll.saturating_add(1)
            };
            return true;
        }

        if key.code == KeyCode::Char('q') {
            if self
                .operation
                .as_ref()
                .is_some_and(|operation| operation.active)
            {
                self.message = Some("Operation still running · O show output".into());
                return true;
            }
            if self.review.dirty() {
                self.discard_confirmation = true;
                self.message = Some("Discard review draft? y/Enter confirm  n/Esc cancel".into());
                return true;
            }
            self.quit = true;
            return false;
        }
        if let Some(view) = match key.code {
            KeyCode::Char('1') => Some(View::Status),
            KeyCode::Char('2') => Some(View::History),
            KeyCode::Char('3') => Some(View::Files),
            _ => None,
        } {
            let changed = self.view != view;
            self.view = view;
            if changed {
                self.diff_fullscreen = false;
                self.visual_anchor = None;
                self.files.visual = None;
                self.pending_g = false;
                self.files.pending_g = false;
                self.active_note = None;
                self.pending_note_delete = false;
                self.pending_note_navigation = None;
                self.preview_prefix = None;
                match view {
                    View::Files => self.reload_files(),
                    View::Status => self.request_selected_diff(),
                    View::History => {
                        self.request_history_diff();
                        self.request_branches();
                    }
                    View::Worktrees => {}
                }
            }
            if view == View::History
                && (self.history_generation != Some(self.generation)
                    || (self.history.is_empty() && !self.history_loading))
            {
                self.request_history();
            }
            return changed;
        }
        if self.view == View::History {
            return self.handle_history_key(key);
        }
        if self.view == View::Files {
            return self.handle_files_key(key);
        }
        if self.view != View::Status {
            return false;
        }
        let handled = match key.code {
            KeyCode::Char('w') => {
                self.focus = match self.focus {
                    Focus::Unstaged => Focus::Staged,
                    Focus::Staged | Focus::Diff => Focus::Unstaged,
                };
                self.request_selected_diff();
                true
            }
            KeyCode::Char('h') if self.focus != Focus::Diff => self.move_tree_left(),
            KeyCode::Char('l') if self.focus != Focus::Diff => {
                if self.move_tree_right() {
                    true
                } else {
                    self.enter_diff(self.focus == Focus::Staged)
                }
            }
            KeyCode::Char('h') if self.focus == Focus::Diff => {
                let old = self.diff_horizontal;
                self.diff_horizontal = self.diff_horizontal.saturating_sub(4);
                old != self.diff_horizontal
            }
            KeyCode::Char('l') if self.focus == Focus::Diff && !self.diff_fullscreen => {
                self.diff_fullscreen = true;
                true
            }
            KeyCode::Char('l') if self.focus == Focus::Diff => {
                let old = self.diff_horizontal;
                self.diff_horizontal = self
                    .diff_horizontal
                    .saturating_add(4)
                    .min(u16::try_from(self.diff_max_width).unwrap_or(u16::MAX));
                old != self.diff_horizontal
            }
            KeyCode::Tab => match self.focus {
                Focus::Staged => self.enter_diff(true),
                Focus::Unstaged => {
                    self.focus = Focus::Staged;
                    self.request_selected_diff();
                    true
                }
                Focus::Diff => {
                    self.focus = Focus::Unstaged;
                    self.request_selected_diff();
                    true
                }
            },
            KeyCode::BackTab => match self.focus {
                Focus::Unstaged => self.enter_diff(false),
                Focus::Staged => {
                    self.focus = Focus::Unstaged;
                    self.request_selected_diff();
                    true
                }
                Focus::Diff => {
                    self.focus = Focus::Staged;
                    self.request_selected_diff();
                    true
                }
            },
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::PageDown => self.move_selection(10),
            KeyCode::PageUp => self.move_selection(-10),
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.move_selection(10)
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.move_selection(-10)
            }
            KeyCode::Char('G') => self.move_to_end(),
            KeyCode::Char('g') => {
                if self.pending_g {
                    self.move_to_start();
                    self.pending_g = false;
                } else {
                    self.pending_g = true;
                }
                true
            }
            KeyCode::Char('n') => self.open_note(false),
            KeyCode::Char('N') => self.open_note(true),
            KeyCode::Char('C') => self.open_file_note(),
            KeyCode::Char('v') if self.focus == Focus::Diff => {
                self.visual_anchor = self.visual_anchor.xor(Some(self.diff_selected));
                true
            }
            KeyCode::Char('e') => self.edit_selected_note(),
            KeyCode::Char('E') => self.edit_note_externally(),
            KeyCode::Char('u') => {
                self.review.undo();
                true
            }
            KeyCode::Char('y') => self.copy_review(),
            KeyCode::Enter => self.stage_selected(),
            KeyCode::Char('r') => self.confirm_revert(),
            KeyCode::Char('c') if self.focus == Focus::Staged => self.prepare_commit(false),
            KeyCode::Char('a') => self.stage_all(),
            KeyCode::Char('f') => self.start_operation(OperationKind::Fetch),
            KeyCode::Char('p') => self.start_operation(OperationKind::Push),
            KeyCode::Char('o') => self.open_selected_file(),
            KeyCode::Char('[') => self.operation.as_mut().is_some_and(|operation| {
                operation.scroll = operation.scroll.saturating_sub(1);
                true
            }),
            KeyCode::Char(']') => self.operation.as_mut().is_some_and(|operation| {
                operation.scroll = operation.scroll.saturating_add(1);
                true
            }),
            KeyCode::Esc if self.focus == Focus::Diff => {
                self.diff_fullscreen = false;
                self.focus = if self.diff_staged {
                    Focus::Staged
                } else {
                    Focus::Unstaged
                };
                true
            }
            KeyCode::Char('R') => {
                self.refresh();
                true
            }
            KeyCode::Char('<') => {
                self.status_pane_percent = self.status_pane_percent.saturating_sub(2).max(20);
                true
            }
            KeyCode::Char('>') => {
                self.status_pane_percent = (self.status_pane_percent + 2).min(45);
                true
            }
            _ => false,
        };
        if key.code != KeyCode::Char('g') {
            self.pending_g = false;
        }
        handled
    }

    fn handle_history_key(&mut self, key: KeyEvent) -> bool {
        if self.history_branches {
            return self.handle_branch_key(key);
        }
        if self.history_detail {
            return self.handle_history_detail_key(key);
        }
        if matches!(key.code, KeyCode::Enter | KeyCode::Char('l')) && !self.history.is_empty() {
            self.history_detail = true;
            self.history_focus = HistoryFocus::Files;
            self.diff_fullscreen = false;
            self.pending_g = false;
            self.request_history_diff();
            return true;
        }
        let old = self.history_selected;
        match key.code {
            KeyCode::Char('b') => {
                self.history_branches = true;
                self.request_branches();
                return true;
            }
            KeyCode::Char('/') => {
                self.history_input = Some(HistoryInput {
                    title: "Search history",
                    value: self.history_query.clone(),
                    kind: HistoryInputKind::Search,
                });
                return true;
            }
            KeyCode::Char('n') => return self.move_history_match(1),
            KeyCode::Char('N') => return self.move_history_match(-1),
            KeyCode::Esc if !self.history_query.is_empty() => {
                self.history_query.clear();
                self.history_matches.clear();
                self.history_match = 0;
                return true;
            }
            KeyCode::Char('a') => {
                self.history_actions = Some((
                    vec![
                        HistoryAction::Reword,
                        HistoryAction::Revert,
                        HistoryAction::Undo,
                        HistoryAction::Uncommit,
                        HistoryAction::SoftReset,
                        HistoryAction::MixedReset,
                    ],
                    0,
                ));
                return true;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.history_selected = self
                    .history_selected
                    .saturating_add(1)
                    .min(self.history.len().saturating_sub(1));
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.history_selected = self.history_selected.saturating_sub(1);
            }
            KeyCode::PageDown => {
                self.history_selected = self
                    .history_selected
                    .saturating_add(10)
                    .min(self.history.len().saturating_sub(1));
            }
            KeyCode::PageUp => self.history_selected = self.history_selected.saturating_sub(10),
            KeyCode::Char('G') => self.history_selected = self.history.len().saturating_sub(1),
            KeyCode::Char('g') if self.pending_g => {
                self.history_selected = 0;
                self.pending_g = false;
            }
            KeyCode::Char('g') => {
                self.pending_g = true;
                return true;
            }
            KeyCode::Char('r') => return self.edit_history_message(),
            _ => {
                self.pending_g = false;
                return false;
            }
        }
        if key.code != KeyCode::Char('g') {
            self.pending_g = false;
        }
        let changed = old != self.history_selected;
        if changed {
            self.sync_history_tree();
            self.history_restore = if self.history_loading && self.history_cursor.is_none() {
                self.history
                    .get(self.history_selected)
                    .map(|entry| entry.id.clone())
            } else {
                None
            };
            self.history_reword_index = None;
        }
        if self.history_selected.saturating_add(40) >= self.history.len() {
            self.request_history();
        }
        changed
    }

    fn handle_history_diff_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc => {
                if self.diff_fullscreen {
                    self.diff_fullscreen = false;
                } else {
                    self.history_focus = HistoryFocus::Files;
                }
                true
            }
            KeyCode::Char('l') => {
                self.diff_fullscreen = true;
                true
            }
            KeyCode::Char('o') => self.open_selected_file(),
            KeyCode::Char('r') => self.edit_history_message(),
            KeyCode::Down | KeyCode::Char('j') => self.move_diff_selection(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_diff_selection(-1),
            KeyCode::PageDown => self.move_diff_selection(10),
            KeyCode::PageUp => self.move_diff_selection(-10),
            KeyCode::Char('n') => self.open_note(false),
            KeyCode::Char('N') => self.open_note(true),
            KeyCode::Char('C') => self.open_file_note(),
            KeyCode::Char('v') => {
                self.visual_anchor = self.visual_anchor.xor(Some(self.diff_selected));
                true
            }
            KeyCode::Char('e') => self.edit_selected_note(),
            KeyCode::Char('E') => self.edit_note_externally(),
            KeyCode::Char('u') => {
                self.review.undo();
                true
            }
            KeyCode::Char('y') => self.copy_review(),
            _ => false,
        }
    }

    fn move_diff_selection(&mut self, amount: isize) -> bool {
        let old = self.diff_selected;
        self.diff_selected = self
            .diff_selected
            .saturating_add_signed(amount)
            .min(self.diff_len().saturating_sub(1));
        old != self.diff_selected
    }

    fn handle_branch_key(&mut self, key: KeyEvent) -> bool {
        let len = self.branches.len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('b') => self.history_branches = false,
            KeyCode::Down | KeyCode::Char('j') => {
                self.branch_selected = self
                    .branch_selected
                    .saturating_add(1)
                    .min(len.saturating_sub(1));
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.branch_selected = self.branch_selected.saturating_sub(1);
            }
            KeyCode::Char('/') => {
                self.history_input = Some(HistoryInput {
                    title: "Search branches",
                    value: String::new(),
                    kind: HistoryInputKind::BranchSearch,
                });
            }
            KeyCode::Char('n') => return self.move_branch_match(1),
            KeyCode::Char('N') => return self.move_branch_match(-1),
            KeyCode::Enter => {
                let Some(branch) = self.branches.get(self.branch_selected) else {
                    return false;
                };
                if branch.is_local {
                    self.send_mutation(Mutation::CheckoutBranch {
                        name: branch.name.clone(),
                    });
                } else {
                    let name = branch
                        .name
                        .split_once('/')
                        .map_or(branch.name.as_str(), |(_, name)| name)
                        .to_owned();
                    self.confirmation = Some(Confirmation {
                        title: "Track remote branch",
                        prompt: format!("Create and check out local branch {name}?"),
                        action: ConfirmAction::Mutation(Mutation::CreateBranch {
                            name,
                            target: branch.id.clone(),
                            checkout: true,
                            upstream: Some(branch.reference.clone()),
                        }),
                    });
                }
            }
            KeyCode::Char('c') => {
                let Some(target) = self
                    .history
                    .get(self.history_selected)
                    .map(|entry| entry.id.clone())
                else {
                    return false;
                };
                self.history_input = Some(HistoryInput {
                    title: "Create branch",
                    value: String::new(),
                    kind: HistoryInputKind::CreateBranch { target },
                });
            }
            KeyCode::Char('r') => {
                let Some(branch) = self
                    .branches
                    .get(self.branch_selected)
                    .filter(|branch| branch.is_local)
                else {
                    return false;
                };
                self.history_input = Some(HistoryInput {
                    title: "Rename branch",
                    value: branch.name.clone(),
                    kind: HistoryInputKind::RenameBranch {
                        reference: branch.reference.clone(),
                    },
                });
            }
            KeyCode::Char('d') => {
                let Some(branch) = self
                    .branches
                    .get(self.branch_selected)
                    .filter(|branch| branch.is_local && !branch.is_head)
                else {
                    return false;
                };
                self.confirmation = Some(Confirmation {
                    title: "Delete branch",
                    prompt: format!(
                        "Delete {} at {}? Recover with: git branch {} {}",
                        branch.name,
                        &branch.id[..8],
                        branch.name,
                        branch.id
                    ),
                    action: ConfirmAction::Mutation(Mutation::DeleteBranch {
                        reference: branch.reference.clone(),
                    }),
                });
            }
            _ => return false,
        }
        true
    }

    fn handle_history_input_key(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Esc {
            self.history_input = None;
            return true;
        }
        if key.code == KeyCode::Enter {
            let input = self
                .history_input
                .take()
                .expect("history input checked above");
            let value = input.value.trim().to_owned();
            match input.kind {
                HistoryInputKind::Search => self.update_history_search(value),
                HistoryInputKind::BranchSearch => {
                    self.branch_query.clone_from(&value);
                    self.select_branch_query(&value);
                }
                HistoryInputKind::CreateBranch { target } if !value.is_empty() => {
                    self.confirmation = Some(Confirmation {
                        title: "Create branch",
                        prompt: format!("Create {value} at {} and check it out?", &target[..8]),
                        action: ConfirmAction::CreateBranch {
                            name: value,
                            target,
                        },
                    });
                }
                HistoryInputKind::RenameBranch { reference } if !value.is_empty() => self
                    .send_mutation(Mutation::RenameBranch {
                        reference,
                        name: value,
                    }),
                _ => {}
            }
            return true;
        }
        let mut changed = false;
        if let Some(input) = &mut self.history_input {
            match key.code {
                KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    input.value.push(character);
                    changed = true;
                }
                KeyCode::Backspace => {
                    input.value.pop();
                    changed = true;
                }
                _ => return false,
            }
        }
        if changed {
            let input = self
                .history_input
                .as_ref()
                .expect("history input checked above");
            let kind = input.kind.clone();
            let value = input.value.clone();
            match kind {
                HistoryInputKind::Search => self.update_history_search(value),
                HistoryInputKind::BranchSearch => {
                    self.branch_query.clone_from(&value);
                    self.select_branch_query(&value);
                }
                _ => {}
            }
        }
        true
    }

    fn update_history_search(&mut self, query: String) {
        self.history_query.clone_from(&query);
        if query.is_empty() {
            self.history_matches.clear();
            self.history_match = 0;
        } else if self
            .queue_repository(Command::HistorySearch {
                generation: self.generation,
                query,
            })
            .is_err()
        {
            self.message = Some("repository operation queue is full".into());
        }
    }

    fn select_history_match(&mut self) {
        let Some(id) = self.history_matches.get(self.history_match) else {
            return;
        };
        if let Some(index) = self.history.iter().position(|entry| &entry.id == id) {
            self.history_restore = None;
            self.history_reword_index = None;
            if self.history_selected != index {
                self.history_selected = index;
                self.sync_history_tree();
            }
        } else {
            self.request_history();
        }
    }

    fn move_history_match(&mut self, amount: isize) -> bool {
        if self.history_matches.is_empty() {
            return false;
        }
        self.history_match = self
            .history_match
            .saturating_add_signed(amount)
            .min(self.history_matches.len() - 1);
        self.select_history_match();
        true
    }

    fn select_branch_query(&mut self, query: &str) {
        if query.is_empty() {
            return;
        }
        if let Some(index) = self
            .branches
            .iter()
            .position(|branch| branch.name.to_lowercase().contains(&query.to_lowercase()))
        {
            self.branch_selected = index;
        }
    }

    fn move_branch_match(&mut self, amount: isize) -> bool {
        let query = self.branch_query.as_str();
        if query.is_empty() || self.branches.is_empty() {
            return false;
        }
        let matches = self
            .branches
            .iter()
            .enumerate()
            .filter_map(|(index, branch)| {
                branch
                    .name
                    .to_lowercase()
                    .contains(&query.to_lowercase())
                    .then_some(index)
            })
            .collect::<Vec<_>>();
        let Some(position) = matches
            .iter()
            .position(|index| *index == self.branch_selected)
        else {
            return false;
        };
        self.branch_selected = matches[position
            .saturating_add_signed(amount)
            .min(matches.len().saturating_sub(1))];
        true
    }

    fn handle_history_action_key(&mut self, key: KeyEvent) -> bool {
        let Some((actions, selected)) = &mut self.history_actions else {
            return false;
        };
        match key.code {
            KeyCode::Esc => {
                self.history_actions = None;
                return true;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                *selected = selected
                    .saturating_add(1)
                    .min(actions.len().saturating_sub(1));
            }
            KeyCode::Up | KeyCode::Char('k') => *selected = selected.saturating_sub(1),
            KeyCode::Enter => {
                let action = actions[*selected];
                self.history_actions = None;
                return self.run_history_action(action);
            }
            _ => return false,
        }
        true
    }

    fn run_history_action(&mut self, action: HistoryAction) -> bool {
        let Some(entry) = self.history.get(self.history_selected).cloned() else {
            return false;
        };
        if matches!(action, HistoryAction::Reword) {
            return self.edit_history_message();
        }
        if matches!(action, HistoryAction::Revert) {
            self.confirmation = Some(Confirmation {
                title: "Revert commit",
                prompt: format!(
                    "Create a commit reverting {} {}?",
                    &entry.id[..8],
                    entry.subject
                ),
                action: ConfirmAction::PrepareRevert(entry.id.clone()),
            });
            return true;
        }
        let target = match action {
            HistoryAction::Undo | HistoryAction::Uncommit => self
                .branches
                .iter()
                .find(|branch| branch.is_head)
                .and_then(|branch| self.history.iter().find(|entry| entry.id == branch.id))
                .and_then(|entry| entry.parents.first())
                .cloned(),
            HistoryAction::SoftReset | HistoryAction::MixedReset => Some(entry.id.clone()),
            _ => None,
        };
        let Some(target) = target else {
            self.request_branches();
            self.message =
                Some("current branch parent is unavailable; refresh and try again".into());
            return true;
        };
        let soft = matches!(action, HistoryAction::Undo | HistoryAction::SoftReset);
        let label = if soft {
            "Keep changes staged"
        } else {
            "Keep changes unstaged"
        };
        self.confirmation = Some(Confirmation {
            title: "Reset branch",
            prompt: format!(
                "Reset the current branch to {}? {label}; working files are preserved.",
                &target[..8]
            ),
            action: ConfirmAction::Mutation(Mutation::Reset { target, soft }),
        });
        true
    }

    fn request_branches(&mut self) {
        if self
            .queue_repository(Command::Branches {
                generation: self.generation,
            })
            .is_err()
        {
            self.message = Some("repository operation queue is full".into());
        }
    }

    fn edit_history_message(&mut self) -> bool {
        let Some(entry) = self.history.get(self.history_selected) else {
            return false;
        };
        if entry.parents.len() > 1 {
            self.message = Some("git history cannot reword merge commits".into());
            return true;
        }
        let Some(command) = self.external_editor.clone() else {
            self.message = Some("no editor configured; set editor, $VISUAL, or $EDITOR".into());
            return true;
        };
        self.effects.push(Effect::EditText {
            command,
            text: entry.message.clone(),
            target: EditTarget::Commit {
                id: entry.id.clone(),
                previous_message: entry.message.clone(),
            },
        });
        true
    }

    fn complete_external(&mut self, reply: ExternalReply) {
        match reply {
            ExternalReply::Edited {
                target: EditTarget::Note,
                result,
            } => {
                if let Some(editor) = &mut self.note_editor {
                    match result {
                        Ok(text) => {
                            editor.cursor = text.len();
                            editor.text = text;
                            editor.error = None;
                        }
                        Err(error) => {
                            editor.error = Some(format!("External editor failed: {error:#}"));
                        }
                    }
                }
            }
            ExternalReply::Edited {
                target:
                    EditTarget::Commit {
                        id,
                        previous_message,
                    },
                result,
            } => match result {
                Ok(message) if message.trim().is_empty() => {
                    self.message = Some("commit message is empty".into());
                }
                Ok(message) if message.trim_end() != previous_message.trim_end() => {
                    self.busy = true;
                    if self
                        .queue_repository(Command::PrepareReword { id, message })
                        .is_err()
                    {
                        self.busy = false;
                        self.message = Some("repository operation queue is full".into());
                    }
                }
                Ok(_) => {}
                Err(error) => self.message = Some(format!("external editor failed: {error:#}")),
            },
            ExternalReply::WorktreeEdited(result) => {
                if let Err(error) = result {
                    let missing = matches!(
                        error.current_context(),
                        crate::runtime::RuntimeError::WorktreeUnavailable(_)
                    );
                    self.message = Some(if missing {
                        error.format_current_context().to_string()
                    } else {
                        format!("Helix failed: {error:#}")
                    });
                    if missing {
                        return;
                    }
                }
                self.schedule_external_refresh(RefreshScope::Status);
            }
            ExternalReply::ReviewCopied { draft, result } => match result {
                Ok(()) => {
                    self.review.mark_exported(draft);
                    self.message = Some("Review copied".into());
                }
                Err(error) => self.message = Some(error.to_string()),
            },
        }
    }

    fn move_history_file(&mut self, direction: MoveSelection) -> bool {
        let changed = self.history_tree.move_selection(direction);
        if changed {
            self.request_history_diff();
        }
        changed
    }

    fn request_history_diff(&mut self) -> bool {
        let Some(id) = self
            .history
            .get(self.history_selected)
            .map(|entry| entry.id.clone())
        else {
            self.clear_history_diff();
            return false;
        };
        let Some(path) = self
            .history_tree
            .selected_file()
            .map(|file| file.full_path_str().to_owned())
        else {
            self.clear_history_diff();
            return false;
        };
        if self.history_diff.as_ref() == Some(&(id.clone(), path.clone())) && self.diff.is_some() {
            return true;
        }
        let request = (self.generation, id.clone(), path.clone());
        if self.history_diff_request.as_ref() == Some(&request) {
            return true;
        }
        self.clear_history_diff();
        if self
            .queue_repository(Command::HistoryDiff {
                generation: self.generation,
                id,
                path,
            })
            .is_ok()
        {
            self.history_diff_request = Some(request);
            true
        } else {
            self.message = Some("repository operation queue is full".into());
            false
        }
    }

    fn sync_history_tree(&mut self) {
        let id = self
            .history
            .get(self.history_selected)
            .map(|entry| entry.id.clone());
        let changed = self.history_detail_id != id;
        if changed {
            self.history_detail_id = id;
            self.history_commit_scroll = 0;
            if self.history_diff.is_some() || self.history_diff_request.is_some() {
                self.clear_history_diff();
            }
        }
        let paths = self
            .history
            .get(self.history_selected)
            .into_iter()
            .flat_map(|entry| &entry.files)
            .map(|file| Path::new(&file.path))
            .collect::<Vec<_>>();
        if let Err(error) = self.history_tree.update(&paths) {
            self.message = Some(format!("failed to build commit file tree: {error}"));
        }
        if changed {
            self.ensure_history_file_selected();
        }
        if self.history_detail && self.view == View::History {
            self.request_history_diff();
        }
    }

    fn append_history_page(&mut self, cursor: Option<HistoryCursor>, page: HistoryPage) {
        let previous_selection = self.history_selected;
        if cursor.is_none() {
            self.history.clear();
            self.history_graph.clear();
            self.history_lanes = history_graph::Graph::default();
            self.history_selected = 0;
        }
        let rows =
            self.history_lanes
                .append(page.entries.iter().map(|entry| history_graph::Commit {
                    id: &entry.id,
                    parents: &entry.parents,
                }));
        self.history_graph.extend(rows);
        if let Some(id) = &self.history_restore
            && let Some(index) = page.entries.iter().position(|entry| &entry.id == id)
        {
            self.history_selected = self.history.len() + index;
            self.history_restore = None;
        }
        self.history.extend(page.entries);
        self.history_cursor = page.next;
        self.history_exhausted = page.next.is_none();
        if let Some(index) = self.history_reword_index
            && (index < self.history.len() || self.history_exhausted)
        {
            self.history_selected = index.min(self.history.len().saturating_sub(1));
            self.history_reword_index = None;
        }
        if self.history_exhausted {
            self.history_restore = None;
        }
        if cursor.is_none() || self.history_selected != previous_selection {
            self.sync_history_tree();
        }
        if !self.history_query.is_empty() {
            self.select_history_match();
        }
        if self.history_restore.is_some() || self.history_reword_index.is_some() {
            self.request_history();
        }
    }

    fn request_history(&mut self) {
        if self.history_generation != Some(self.generation) {
            self.history_loading = false;
            self.history_cursor = None;
            self.history_exhausted = false;
            if self.history_restore.is_none() && self.history_reword_index.is_none() {
                self.history_restore = self
                    .history
                    .get(self.history_selected)
                    .map(|entry| entry.id.clone());
            }
            self.history_generation = Some(self.generation);
        }
        if self.history_loading || self.history_exhausted {
            return;
        }
        if self
            .queue_repository(Command::History {
                generation: self.generation,
                cursor: self.history_cursor,
            })
            .is_ok()
        {
            self.history_loading = true;
        } else {
            self.message = Some("repository operation queue is full".into());
        }
    }

    fn handle_editor_key(&mut self, key: KeyEvent) -> bool {
        if self
            .operation
            .as_ref()
            .is_some_and(|operation| operation.active && operation.kind == OperationKind::Commit)
            && matches!(key.code, KeyCode::Esc | KeyCode::Char('1' | '2' | '3'))
        {
            self.commit_editor_hidden = true;
            if key.code != KeyCode::Esc {
                self.handle_key(key);
            }
            return true;
        }
        if self.busy
            || self
                .operation
                .as_ref()
                .is_some_and(|operation| operation.active)
        {
            return true;
        }
        if key.code == KeyCode::Esc {
            let abort_revert = self
                .editor
                .as_ref()
                .is_some_and(|editor| matches!(editor.kind, CommitKind::Revert));
            if abort_revert {
                self.confirmation = Some(Confirmation {
                    title: "Abort revert",
                    prompt: "Reset tracked files to HEAD and abort revert? All tracked changes and later edits will be lost.".into(),
                    action: ConfirmAction::AbortRevert,
                });
            } else {
                self.editor = None;
            }
            return true;
        }
        if key.code == KeyCode::Char('a') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return self.prepare_commit(true);
        }
        if matches!(key.code, KeyCode::Char('d' | 's'))
            && key.modifiers.contains(KeyModifiers::CONTROL)
        {
            let editor = self.editor.as_ref().expect("editor checked above");
            if editor.message.trim().is_empty() {
                self.message = Some("commit message is empty".into());
            } else {
                self.send_mutation(Mutation::Commit {
                    kind: editor.kind,
                    message: editor.message.clone(),
                });
            }
            return true;
        }
        let editor = self.editor.as_mut().expect("editor checked above");
        match key.code {
            KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                editor.message.push(character);
            }
            KeyCode::Enter => editor.message.push('\n'),
            KeyCode::Backspace => {
                editor.message.pop();
            }
            _ => return false,
        }
        true
    }

    fn handle_note_editor_key(&mut self, key: KeyEvent) -> bool {
        let editor = self
            .note_editor
            .as_mut()
            .expect("note editor checked above");
        if editor.discard_confirmation {
            match key.code {
                KeyCode::Char('y') | KeyCode::Enter => self.note_editor = None,
                KeyCode::Char('n') | KeyCode::Esc => editor.discard_confirmation = false,
                _ => return false,
            }
            return true;
        }
        if key.code == KeyCode::Esc {
            if editor.dirty() {
                editor.discard_confirmation = true;
            } else {
                self.note_editor = None;
            }
            return true;
        }
        if (key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL))
            || (key.code == KeyCode::Enter && key.modifiers.is_empty())
        {
            return self.save_note_editor();
        }
        self.note_editor
            .as_mut()
            .expect("note editor checked above")
            .input(key)
    }

    fn save_note_editor(&mut self) -> bool {
        let editor = self
            .note_editor
            .as_mut()
            .expect("note editor checked above");
        if editor.text.trim().is_empty() {
            editor.error = Some("Comment cannot be blank".into());
            return true;
        }
        let editor = self.note_editor.take().expect("note editor checked above");
        let result = match editor.id {
            Some(id) => self.review.edit(id, editor.text),
            None => self.review.add(editor.text, editor.target, editor.anchor),
        };
        self.message = Some(result.err().map_or_else(
            || "Comment saved · y copy review".into(),
            |error| error.to_string(),
        ));
        true
    }

    fn copy_review(&mut self) -> bool {
        let text = match review::markdown(&self.review.draft) {
            Ok(text) => text,
            Err(error) => {
                self.message = Some(error.to_string());
                return true;
            }
        };
        self.effects.push(Effect::CopyReview {
            command: self.clipboard.clone(),
            text,
            draft: self.review.draft.clone(),
        });
        true
    }

    fn handle_confirmation_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('y') | KeyCode::Enter => {
                if self.confirmation.as_ref().is_some_and(|confirmation| {
                    matches!(
                        confirmation.action,
                        ConfirmAction::AbortRevert | ConfirmAction::PrepareRevert(_)
                    )
                }) && (self.busy
                    || self
                        .operation
                        .as_ref()
                        .is_some_and(|operation| operation.active))
                {
                    self.message = Some(
                        "Wait for the current operation before changing the repository".into(),
                    );
                    return true;
                }
                let confirmation = self
                    .confirmation
                    .take()
                    .expect("confirmation checked above");
                match confirmation.action {
                    ConfirmAction::Mutation(mutation) => self.send_mutation(mutation),
                    ConfirmAction::AbortRevert => {
                        self.send_mutation(Mutation::AbortRevert);
                        if self.busy {
                            self.editor = None;
                        }
                    }
                    ConfirmAction::PrepareRevert(id) => {
                        self.busy = true;
                        if self
                            .queue_repository(Command::PrepareRevert { id })
                            .is_err()
                        {
                            self.busy = false;
                            self.message = Some("repository operation queue is full".into());
                        }
                    }
                    ConfirmAction::CreateBranch { name, target } => {
                        self.send_mutation(Mutation::CreateBranch {
                            name,
                            target,
                            checkout: true,
                            upstream: None,
                        });
                    }
                }
                true
            }
            KeyCode::Char('n') => {
                let confirmation = self
                    .confirmation
                    .take()
                    .expect("confirmation checked above");
                if let ConfirmAction::CreateBranch { name, target } = confirmation.action {
                    self.send_mutation(Mutation::CreateBranch {
                        name,
                        target,
                        checkout: false,
                        upstream: None,
                    });
                }
                true
            }
            KeyCode::Esc => {
                self.confirmation = None;
                true
            }
            _ => false,
        }
    }

    fn refresh(&mut self) {
        self.last_fallback_refresh = self.now;
        self.diff = None;
        self.diff_key = None;
        self.request_status_refresh();
    }

    fn request_status_refresh(&mut self) -> bool {
        if self.view == View::Files {
            self.reload_files();
        }
        self.generation = self.generation.wrapping_add(1);
        self.history_loading = false;
        if self
            .queue_repository(Command::Refresh {
                generation: self.generation,
            })
            .is_ok()
        {
            self.busy = true;
            self.status_refresh_in_flight = true;
            true
        } else {
            self.message = Some("repository operation queue is full".into());
            false
        }
    }

    fn schedule_external_refresh(&mut self, refresh: RefreshScope) {
        self.pending_refresh.merge(refresh);
        self.flush_external_refresh();
    }

    fn flush_external_refresh(&mut self) {
        if self.status_refresh_in_flight || matches!(self.pending_refresh, RefreshScope::None) {
            return;
        }
        let refresh = std::mem::take(&mut self.pending_refresh);
        let refresh_history = matches!(refresh, RefreshScope::History)
            && (self.view == View::History || !self.history.is_empty());
        if self.request_status_refresh() && refresh_history {
            self.request_history();
        } else if !self.status_refresh_in_flight {
            self.pending_refresh.merge(refresh);
        }
    }

    fn request_selected_diff(&mut self) {
        let Some(key) = self.selected_key() else {
            self.history_diff = None;
            self.diff = None;
            self.diff_key = None;
            return;
        };
        // Refresh the same file in place; never label an old file's content as a new selection.
        if self.history_diff.take().is_some() || self.diff_key.as_ref() != Some(&key) {
            self.diff = None;
            self.diff_key = Some(key.clone());
            self.syntax.clear();
            self.emphasis.clear();
            self.diff_selected = 0;
            self.diff_horizontal = 0;
            self.visual_anchor = None;
            self.active_note = None;
        }
        if self
            .queue_repository(Command::Diff {
                generation: self.generation,
                key,
            })
            .is_err()
        {
            self.diff = None;
            self.diff_key = None;
            self.message = Some("repository operation queue is full".into());
        }
    }

    fn open_selected_file(&mut self) -> bool {
        let key = if self.view == View::History {
            self.diff_key.clone()
        } else {
            self.selected_key()
        };
        let Some(key) = key else {
            return false;
        };
        let worktree_path = if self.view == View::History {
            self.history_diff
                .as_ref()
                .map_or(key.path.as_str(), |(_, path)| path.as_str())
        } else {
            &key.path
        };
        let line = if self.view == View::History || self.focus == Focus::Diff {
            self.selected_line_with_hunk()
                .and_then(|(line, _)| line.position.new_lineno)
        } else {
            None
        };
        self.effects.push(Effect::EditWorktree {
            path: self.root.join(worktree_path),
            relative: worktree_path.to_owned(),
            line,
        });
        true
    }

    fn selected_key(&self) -> Option<DiffKey> {
        let staged = match self.focus {
            Focus::Unstaged => false,
            Focus::Staged => true,
            Focus::Diff => self.diff_staged,
        };
        let tree = if staged {
            &self.staged_tree
        } else {
            &self.unstaged_tree
        };
        Some(DiffKey {
            path: tree.selected_file()?.full_path_str().to_owned(),
            staged,
        })
    }

    fn enter_diff(&mut self, staged: bool) -> bool {
        if self.selected_status(staged).is_none() {
            return false;
        }
        self.diff_staged = staged;
        self.focus = Focus::Diff;
        if self.selected_key().as_ref() != self.diff_key.as_ref() {
            self.request_selected_diff();
        }
        true
    }

    fn move_tree_left(&mut self) -> bool {
        match self.focus {
            Focus::Unstaged => self.unstaged_tree.move_selection(MoveSelection::Left),
            Focus::Staged => self.staged_tree.move_selection(MoveSelection::Left),
            Focus::Diff => false,
        }
    }

    fn move_tree_right(&mut self) -> bool {
        let tree = match self.focus {
            Focus::Unstaged => &mut self.unstaged_tree,
            Focus::Staged => &mut self.staged_tree,
            Focus::Diff => return false,
        };
        if tree.selected_file().is_some() {
            return false;
        }
        tree.move_selection(MoveSelection::Right)
    }

    fn selected_status(&self, staged: bool) -> Option<&StatusItem> {
        let tree = if staged {
            &self.staged_tree
        } else {
            &self.unstaged_tree
        };
        let path = tree.selected_file()?.full_path_str();
        let items = if staged { &self.staged } else { &self.unstaged };
        items.iter().find(|item| item.path == path)
    }

    fn move_selection(&mut self, amount: isize) -> bool {
        let direction = match amount {
            ..=-2 => MoveSelection::PageUp,
            -1 => MoveSelection::Up,
            0 => return false,
            1 => MoveSelection::Down,
            2.. => MoveSelection::PageDown,
        };
        let changed = match self.focus {
            Focus::Unstaged => self.unstaged_tree.move_selection(direction),
            Focus::Staged => self.staged_tree.move_selection(direction),
            Focus::Diff => {
                let old = self.diff_selected;
                self.diff_selected = self
                    .diff_selected
                    .saturating_add_signed(amount)
                    .min(self.diff_len().saturating_sub(1));
                old != self.diff_selected
            }
        };
        if changed && self.focus != Focus::Diff {
            self.request_selected_diff();
        }
        changed
    }

    fn move_to_hunk(&mut self, direction: HunkDirection) -> bool {
        let Some(diff) = &self.diff else {
            return false;
        };
        let mut headers = diff
            .hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .enumerate()
            .filter_map(|(index, line)| (line.line_type == DiffLineType::Header).then_some(index));
        let target = match direction {
            HunkDirection::Previous => headers.filter(|&index| index < self.diff_selected).last(),
            HunkDirection::Next => headers.find(|&index| index > self.diff_selected),
        };
        let Some(target) = target else {
            return false;
        };
        self.diff_selected = target;
        true
    }

    fn move_to_start(&mut self) {
        match self.focus {
            Focus::Unstaged => {
                self.unstaged_tree.move_selection(MoveSelection::Top);
            }
            Focus::Staged => {
                self.staged_tree.move_selection(MoveSelection::Top);
            }
            Focus::Diff => self.diff_selected = 0,
        }
        if self.focus != Focus::Diff {
            self.request_selected_diff();
        }
    }

    fn move_to_end(&mut self) -> bool {
        match self.focus {
            Focus::Unstaged => {
                self.unstaged_tree.move_selection(MoveSelection::End);
            }
            Focus::Staged => {
                self.staged_tree.move_selection(MoveSelection::End);
            }
            Focus::Diff => self.diff_selected = self.diff_len().saturating_sub(1),
        }
        if self.focus != Focus::Diff {
            self.request_selected_diff();
        }
        true
    }

    fn stage_selected(&mut self) -> bool {
        if self.busy {
            return false;
        }
        let mutation = match self.focus {
            Focus::Unstaged => self.selected_status(false).map_or_else(
                || {
                    self.unstaged_tree
                        .selected_item()
                        .map(|item| Mutation::StageDirectory {
                            path: item.info().full_path_str().to_owned(),
                        })
                },
                |item| {
                    Some(Mutation::StageFile {
                        path: item.path.clone(),
                        status: item.status,
                    })
                },
            ),
            Focus::Staged => self.selected_status(true).map_or_else(
                || {
                    self.staged_tree
                        .selected_item()
                        .map(|item| Mutation::UnstageDirectory {
                            path: item.info().full_path_str().to_owned(),
                        })
                },
                |item| {
                    Some(Mutation::UnstageFile {
                        path: item.path.clone(),
                    })
                },
            ),
            Focus::Diff => self.diff_mutation(false),
        };
        if let Some(mutation) = mutation {
            self.send_mutation(mutation);
            true
        } else {
            false
        }
    }

    fn stage_all(&mut self) -> bool {
        if self.busy {
            return false;
        }
        let mutation = match self.focus {
            Focus::Unstaged if !self.unstaged.is_empty() => {
                Some(Mutation::StageDirectory { path: "*".into() })
            }
            Focus::Staged if !self.staged.is_empty() => {
                Some(Mutation::UnstageDirectory { path: "*".into() })
            }
            _ => None,
        };
        if let Some(mutation) = mutation {
            self.send_mutation(mutation);
            true
        } else {
            false
        }
    }

    fn confirm_revert(&mut self) -> bool {
        if self.busy {
            return false;
        }
        let mutation = match self.focus {
            Focus::Unstaged => self
                .selected_status(false)
                .map(|item| Mutation::RevertFile {
                    path: item.path.clone(),
                }),
            Focus::Staged => None,
            Focus::Diff => self.diff_mutation(true),
        };
        let Some(mutation) = mutation else {
            return false;
        };
        self.confirmation = Some(Confirmation {
            title: "Discard change",
            prompt: "Discard the selected working-tree change?".into(),
            action: ConfirmAction::Mutation(mutation),
        });
        true
    }

    fn open_file_note(&mut self) -> bool {
        let Some(path) = self.review_diff_path() else {
            return false;
        };
        self.note_editor = Some(NoteEditor::new(
            None,
            Target::File { path },
            None,
            String::new(),
        ));
        true
    }

    fn open_note(&mut self, hunk: bool) -> bool {
        if self.view == View::Files && self.files.request.mode != crate::files::Mode::History {
            return !hunk && self.open_source_note(false);
        }
        let Some(path) = self.review_diff_path() else {
            return false;
        };
        let Some(diff) = self.review_diff() else {
            return false;
        };
        let (selected, visual) = if self.view == View::Files {
            (self.files.selected, self.files.visual)
        } else {
            (self.diff_selected, self.visual_anchor)
        };
        match selection::diff_note(diff, path, selected, visual, self.generation, hunk) {
            Ok((target, anchor)) => {
                self.visual_anchor = None;
                self.files.visual = None;
                self.note_editor = Some(NoteEditor::new(None, target, anchor, String::new()));
            }
            Err(message) => self.message = Some(message),
        }
        true
    }

    fn selected_line_with_hunk(&self) -> Option<(&asyncgit::DiffLine, usize)> {
        self.line_at(self.diff_selected)
    }
    fn line_at(&self, index: usize) -> Option<(&asyncgit::DiffLine, usize)> {
        let mut current = 0;
        for (hunk, h) in self.diff.as_ref()?.hunks.iter().enumerate() {
            for line in &h.lines {
                if current == index {
                    return Some((line, hunk));
                }
                current += 1;
            }
        }
        None
    }
    fn edit_selected_note(&mut self) -> bool {
        self.choose_note(NoteAction::Edit)
    }
    fn edit_note_externally(&mut self) -> bool {
        if self.external_editor.is_none() {
            self.message = Some("no editor configured; set editor, $VISUAL, or $EDITOR".into());
            return true;
        }
        if self.choose_note(NoteAction::External) {
            return true;
        }
        if !self.open_note(false) {
            return false;
        }
        self.run_note_external_editor();
        true
    }

    fn diff_mutation(&self, revert: bool) -> Option<Mutation> {
        let key = self.diff_key.clone()?;
        if revert && key.staged {
            return None;
        }
        match self.selected_diff_row()? {
            DiffRow::Header(hash) => Some(if revert {
                Mutation::RevertHunk { key, hash }
            } else if key.staged {
                Mutation::UnstageHunk { key, hash }
            } else {
                Mutation::StageHunk { key, hash }
            }),
            DiffRow::Line(line, DiffLineType::Add | DiffLineType::Delete) => Some(if revert {
                Mutation::RevertLine { key, line }
            } else if key.staged {
                Mutation::UnstageLine { key, line }
            } else {
                Mutation::StageLine { key, line }
            }),
            DiffRow::Line(_, DiffLineType::None | DiffLineType::Header) => None,
        }
    }

    fn selected_diff_row(&self) -> Option<DiffRow> {
        let diff = self.diff.as_ref()?;
        let mut index = 0;
        for hunk in &diff.hunks {
            for line in &hunk.lines {
                if index == self.diff_selected {
                    return Some(if line.line_type == DiffLineType::Header {
                        DiffRow::Header(hunk.header_hash)
                    } else {
                        DiffRow::Line(line.position, line.line_type)
                    });
                }
                index += 1;
            }
        }
        None
    }

    fn prepare_commit(&mut self, amend: bool) -> bool {
        if self.busy
            || self
                .operation
                .as_ref()
                .is_some_and(|operation| operation.active)
            || self.staged.is_empty() && !amend
        {
            return false;
        }
        self.busy = true;
        self.operation = Some(OperationState {
            kind: OperationKind::Commit,
            started: self.now,
            output: Vec::new(),
            drawer_open: false,
            scroll: 0,
            active: true,
            ansi_escape: false,
        });
        if self
            .queue_repository(Command::PrepareCommit { amend })
            .is_err()
        {
            self.busy = false;
            self.operation = None;
            self.message = Some("repository operation queue is full".into());
            return false;
        }
        true
    }

    fn send_mutation(&mut self, mutation: Mutation) {
        if self
            .operation
            .as_ref()
            .is_some_and(|operation| operation.active)
        {
            self.message =
                Some("Wait for the current operation before changing the repository".into());
            return;
        }
        self.busy = true;
        self.message = None;
        if matches!(&mutation, Mutation::Commit { .. }) {
            if let Some(operation) = &mut self.operation {
                operation.kind = OperationKind::Commit;
                operation.started = self.now;
                operation.active = true;
            } else {
                self.operation = Some(OperationState {
                    kind: OperationKind::Commit,
                    started: self.now,
                    output: Vec::new(),
                    drawer_open: false,
                    scroll: 0,
                    active: true,
                    ansi_escape: false,
                });
            }
        }
        if self.queue_repository(Command::Mutate(mutation)).is_err() {
            self.busy = false;
            if let Some(operation) = &mut self.operation
                && operation.kind == OperationKind::Commit
            {
                operation.active = false;
            }
            self.message = Some("repository operation queue is full".into());
        }
    }

    fn start_operation(&mut self, kind: OperationKind) -> bool {
        if self.busy
            || self
                .operation
                .as_ref()
                .is_some_and(|operation| operation.active)
        {
            return false;
        }
        self.busy = true;
        self.message = None;
        self.operation = Some(OperationState {
            kind,
            started: self.now,
            output: Vec::new(),
            drawer_open: false,
            scroll: 0,
            active: true,
            ansi_escape: false,
        });
        if self.queue_repository(Command::Operate(kind)).is_err() {
            self.busy = false;
            self.operation = None;
            self.message = Some("repository operation queue is full".into());
            return false;
        }
        true
    }

    fn append_operation_output(&mut self, bytes: &[u8]) {
        let Some(operation) = &mut self.operation else {
            return;
        };
        if operation.kind != OperationKind::Commit {
            operation.drawer_open = true;
        }
        for &byte in bytes {
            if operation.ansi_escape {
                if byte.is_ascii_alphabetic() {
                    operation.ansi_escape = false;
                }
                continue;
            }
            match byte {
                0x1b => operation.ansi_escape = true,
                b'\n' | b'\t' | 0x20..=0x7e | 0x80..=0xff => operation.output.push(byte),
                _ => {}
            }
        }
        if operation.output.len() > OPERATION_OUTPUT_LIMIT {
            let excess = operation.output.len() - OPERATION_OUTPUT_LIMIT;
            operation.output.drain(..excess);
        }
        operation.scroll = u16::try_from(
            operation
                .output
                .split(|&byte| byte == b'\n')
                .count()
                .saturating_sub(2),
        )
        .unwrap_or(u16::MAX);
    }

    pub fn tick(&mut self) -> bool {
        let operation_active = self
            .operation
            .as_ref()
            .is_some_and(|operation| operation.active);
        let fallback_due =
            self.now.duration_since(self.last_fallback_refresh) >= FALLBACK_REFRESH_INTERVAL;
        if fallback_due {
            self.last_fallback_refresh = self.now;
            self.schedule_external_refresh(RefreshScope::History);
        }
        operation_active || fallback_due
    }

    fn diff_len(&self) -> usize {
        self.diff.as_ref().map_or(0, |diff| diff.lines)
    }

    pub fn draw(&self, frame: &mut Frame, render: &mut RenderState) {
        let [tabs, body, footer] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        self.draw_tabs(frame, tabs);
        match self.view {
            View::Status => self.draw_status(frame, body, render),
            View::History => self.draw_history(frame, body, render),
            View::Files => self.draw_source_view(frame, body, render),
            View::Worktrees => {
                frame.render_widget(Paragraph::new(format!("{} view", self.view.title())), body);
            }
        }
        self.draw_footer(frame, footer);
        self.draw_operation_drawer(frame);
        if self.help_open {
            self.draw_help(frame, render);
        }
        if let Some(editor) = &self.editor
            && !self.commit_editor_hidden
            && self.note_editor.is_none()
            && self.note_chooser.is_none()
            && self.history_input.is_none()
            && self.history_actions.is_none()
            && !self.help_open
        {
            self.draw_editor(frame, editor);
        }
        if let Some(input) = &self.history_input {
            let area = centered_size(frame.area(), 64, 3);
            frame.render_widget(Clear, area);
            frame.render_widget(
                Paragraph::new(input.value.as_str())
                    .block(Block::default().title(input.title).borders(Borders::ALL)),
                area,
            );
        }
        if let Some((actions, selected)) = &self.history_actions {
            let area = centered_size(
                frame.area(),
                36,
                u16::try_from(actions.len())
                    .unwrap_or(u16::MAX)
                    .saturating_add(2),
            );
            let lines = actions
                .iter()
                .enumerate()
                .map(|(index, action)| {
                    let label = match action {
                        HistoryAction::Reword => "Reword",
                        HistoryAction::Revert => "Revert",
                        HistoryAction::Undo => "Undo last commit",
                        HistoryAction::Uncommit => "Uncommit and unstage",
                        HistoryAction::SoftReset => "Soft reset to selection",
                        HistoryAction::MixedReset => "Mixed reset to selection",
                    };
                    Line::styled(
                        label,
                        if index == *selected {
                            Style::default().bg(Color::DarkGray).fg(Color::White)
                        } else {
                            Style::default()
                        },
                    )
                })
                .collect::<Vec<_>>();
            frame.render_widget(Clear, area);
            frame.render_widget(
                Paragraph::new(lines).block(
                    Block::default()
                        .title("Commit action")
                        .borders(Borders::ALL),
                ),
                area,
            );
        }
        if let Some(confirmation) = &self.confirmation {
            Self::draw_confirmation(frame, confirmation);
        } else if self.discard_confirmation {
            Self::draw_confirmation_prompt(frame, "Discard review", "Discard unexported feedback?");
        }
        self.draw_note_overlays(frame);
    }

    fn draw_branches(&self, frame: &mut Frame, area: Rect) {
        let [list, detail] =
            Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)])
                .areas(area);
        let height = list.height.saturating_sub(2) as usize;
        let start = viewport_start(self.branch_selected, self.branches.len(), height);
        let lines = self
            .branches
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(index, branch)| {
                let kind = if branch.is_local { "local " } else { "remote" };
                let head = if branch.is_head { '*' } else { ' ' };
                let upstream = branch
                    .upstream
                    .as_ref()
                    .map(|value| format!(" → {value}"))
                    .unwrap_or_default();
                let style = if index == self.branch_selected {
                    Style::default().bg(Color::DarkGray).fg(Color::White)
                } else {
                    Style::default().fg(if branch.is_local {
                        Color::White
                    } else {
                        Color::Blue
                    })
                };
                Line::styled(format!("{head} {kind:6} {}{upstream}", branch.name), style)
            })
            .collect::<Vec<_>>();
        frame.render_widget(
            Paragraph::new(lines).block(Block::default().title("Branches").borders(Borders::ALL)),
            list,
        );
        let text = self.branches.get(self.branch_selected).map_or_else(
            || Text::from("No branches"),
            |branch| {
                Text::from(vec![
                    Line::from(branch.name.clone()),
                    Line::from(format!("{}  {}", &branch.id[..8], branch.subject)),
                    Line::from(branch.upstream.as_ref().map_or_else(
                        || "No upstream".into(),
                        |upstream| format!("Upstream: {upstream}"),
                    )),
                    Line::from(""),
                    Line::from("Enter checkout  c create  r rename  d delete"),
                ])
            },
        );
        frame.render_widget(
            Paragraph::new(text)
                .wrap(Wrap { trim: false })
                .block(Block::default().title("Branch tip").borders(Borders::ALL)),
            detail,
        );
    }

    fn draw_status(&self, frame: &mut Frame, area: Rect, render: &mut RenderState) {
        if self.diff_fullscreen {
            self.draw_diff(frame, area);
            return;
        }
        let [files, diff] = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(self.status_pane_percent),
                Constraint::Percentage(100 - self.status_pane_percent),
            ])
            .areas(area);
        let (unstaged_height, staged_height) = match self.focus {
            Focus::Unstaged => (67, 33),
            Focus::Staged => (33, 67),
            Focus::Diff => (50, 50),
        };
        let [unstaged, staged] = Layout::vertical([
            Constraint::Percentage(unstaged_height),
            Constraint::Percentage(staged_height),
        ])
        .areas(files);
        render.metrics.unstaged_height = Some(usize::from(unstaged.height.saturating_sub(2)));
        render.metrics.staged_height = Some(usize::from(staged.height.saturating_sub(2)));
        self.draw_files(
            frame,
            unstaged,
            "Unstaged",
            &self.unstaged,
            &self.unstaged_tree,
            Focus::Unstaged,
        );
        self.draw_files(
            frame,
            staged,
            "Staged",
            &self.staged,
            &self.staged_tree,
            Focus::Staged,
        );
        self.draw_diff(frame, diff);
    }

    fn draw_files(
        &self,
        frame: &mut Frame,
        area: Rect,
        title: &str,
        items: &[StatusItem],
        tree: &FileTree,
        focus: Focus,
    ) {
        let height = area.height.saturating_sub(2) as usize;
        let width = area.width.saturating_sub(2) as usize;
        let visual = tree
            .visual_selection()
            .copied()
            .unwrap_or(crate::file_tree::VisualSelection { count: 0, index: 0 });
        let start = viewport_start(visual.index, visual.count, height);
        let lines = tree
            .iterate(start, height)
            .map(|(entry, selected)| {
                let info = entry.info();
                let indent = "  ".repeat(info.indent() as usize);
                let active = self.focus == focus && selected;
                let status = (!entry.kind().is_path()).then(|| {
                    items
                        .iter()
                        .find(|item| item.path == info.full_path_str())
                        .map_or(StatusItemType::Modified, |item| item.status)
                });
                let style = if active {
                    chrome::selection_style(true)
                } else {
                    Style::default().fg(status.map_or(Color::White, status_color))
                };
                let mut text = status.map_or_else(
                    || {
                        format!(
                            "  {indent}{}{}",
                            if entry.kind().is_path_collapsed() {
                                '▸'
                            } else {
                                '▾'
                            },
                            info.path_str()
                        )
                    },
                    |status| format!("{} {indent}{}", status_marker(status), info.path_str()),
                );
                text = chrome::fit(&text, width);
                if active {
                    text.push_str(
                        &" ".repeat(width.saturating_sub(UnicodeWidthStr::width(text.as_str()))),
                    );
                }
                Line::styled(text, style)
            })
            .collect::<Vec<_>>();
        let lines = if items.is_empty() {
            vec![Line::styled(
                if focus == Focus::Staged {
                    "No staged changes"
                } else {
                    "Working tree clean"
                },
                Style::default().fg(Color::DarkGray),
            )]
        } else {
            lines
        };
        frame.render_widget(
            Paragraph::new(lines).block(
                Block::default()
                    .title(format!(" {title} · {} ", items.len()))
                    .borders(Borders::ALL)
                    .border_style(chrome::panel_border(self.focus == focus)),
            ),
            area,
        );
    }

    fn draw_diff(&self, frame: &mut Frame, area: Rect) {
        let focused = self.view == View::History && self.history_focus == HistoryFocus::Diff
            || self.view == View::Status && self.focus == Focus::Diff;
        let path = if self.view == View::History {
            self.history_diff.as_ref().map(|(_, path)| path.as_str())
        } else {
            self.diff_key.as_ref().map(|key| key.path.as_str())
        };
        let title = path.map_or_else(|| " Diff ".into(), |path| format!(" Diff · {path} "));
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(chrome::panel_border(focused));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let rows = if let (Some(diff), Some(key)) = (&self.diff, &self.diff_key) {
            self.annotated_diff_rows(DiffProjection {
                diff,
                path: &key.path,
                syntax: &self.syntax,
                emphasis: &self.emphasis,
                selected: self.diff_selected,
                horizontal: self.diff_horizontal as usize,
                visual: self.visual_anchor,
                focused,
                width: inner.width as usize,
                height: inner.height as usize,
            })
        } else {
            let mut rows = note_ui::RowProjection::new(inner.height as usize);
            rows.focus_here(0);
            if let Some(key) = &self.diff_key {
                for note in &self.review.draft.notes {
                    if matches!(&note.target, Target::File { path } if path == &key.path)
                        && self
                            .note_editor
                            .as_ref()
                            .is_none_or(|editor| editor.id != Some(note.id))
                    {
                        rows.extend(note_lines(
                            note,
                            inner.width as usize,
                            inner.height as usize,
                        ));
                    }
                }
                if let Some(editor) = &self.note_editor
                    && matches!(&editor.target, Target::File { path } | Target::Hunk { path, .. } | Target::Lines { path, .. } if path == &key.path)
                {
                    rows.focus_here(note_editor_cursor_row(
                        editor,
                        inner.width as usize,
                        inner.height as usize,
                    ));
                    rows.extend(note_editor_lines(
                        editor,
                        inner.width as usize,
                        inner.height as usize,
                    ));
                }
            }
            if rows.is_empty() {
                rows.push(Line::styled(
                    if path.is_some() {
                        "Loading diff…"
                    } else {
                        "Select a file to inspect its changes"
                    },
                    Style::default().fg(Color::DarkGray),
                ));
            }
            rows.finish()
        };
        frame.render_widget(Paragraph::new(rows), inner);
    }

    fn draw_operation_drawer(&self, frame: &mut Frame) {
        let Some(operation) = &self.operation else {
            return;
        };
        if !operation.drawer_open {
            return;
        }
        let full = frame.area();
        let height = (full.height / 3).max(5).min(full.height);
        let area = Rect::new(
            full.x,
            full.bottom().saturating_sub(height + 1),
            full.width,
            height,
        );
        let output = String::from_utf8_lossy(&operation.output);
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(output.as_ref())
                .scroll((operation.scroll, 0))
                .block(
                    Block::default()
                        .title(format!(
                            "{} output  [/] scroll  O close",
                            operation.kind.label()
                        ))
                        .borders(Borders::TOP),
                ),
            area,
        );
    }

    fn draw_editor(&self, frame: &mut Frame, editor: &CommitEditor) {
        let area = centered(frame.area(), 60, 20);
        frame.render_widget(Clear, area);
        let title = match editor.kind {
            CommitKind::Normal => "Commit",
            CommitKind::Amend(_) => "Amend",
            CommitKind::Revert => "Revert commit",
        };
        let message = if editor.message.is_empty() {
            Text::from(Line::styled(
                "type commit message...",
                Style::default().fg(Color::DarkGray),
            ))
        } else {
            Text::from(editor.message.as_str())
        };
        frame.render_widget(
            Paragraph::new(message).wrap(Wrap { trim: false }).block(
                Block::default()
                    .title(Span::styled(
                        title,
                        Style::default().add_modifier(Modifier::BOLD),
                    ))
                    .borders(Borders::ALL),
            ),
            area,
        );
        let first_line_chars = editor
            .message
            .lines()
            .next()
            .map_or(0, |line| line.chars().count());
        frame.render_widget(
            Paragraph::new(format!("───[{first_line_chars} chars]┘")).alignment(Alignment::Right),
            Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
        );
        self.draw_commit_output(frame, area);
    }

    fn draw_commit_output(&self, frame: &mut Frame, editor_area: Rect) {
        let Some(operation) = &self.operation else {
            return;
        };
        if operation.kind != OperationKind::Commit || operation.output.is_empty() {
            return;
        }
        let available_height = frame.area().bottom().saturating_sub(editor_area.bottom());
        if available_height < 3 {
            return;
        }
        let output = String::from_utf8_lossy(&operation.output);
        let line_count = output.lines().count().max(1);
        let height = u16::try_from(line_count.saturating_add(2).clamp(3, 8))
            .unwrap_or(8)
            .min(available_height);
        let scroll = u16::try_from(line_count.saturating_sub(height.saturating_sub(2) as usize))
            .unwrap_or(u16::MAX);
        let area = Rect::new(
            editor_area.x,
            editor_area.bottom(),
            editor_area.width,
            height,
        );
        let indicator = if operation.active {
            const SPINNER: [char; 8] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧'];
            SPINNER[(self
                .now
                .saturating_duration_since(operation.started)
                .as_millis()
                / 80) as usize
                % SPINNER.len()]
        } else {
            '×'
        };
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(output.as_ref()).scroll((scroll, 0)).block(
                Block::default()
                    .title(format!("Commit output  {indicator}"))
                    .borders(Borders::ALL),
            ),
            area,
        );
    }

    fn draw_confirmation(frame: &mut Frame, confirmation: &Confirmation) {
        Self::draw_confirmation_prompt(frame, confirmation.title, &confirmation.prompt);
    }

    fn draw_confirmation_prompt(frame: &mut Frame, title: &str, prompt: &str) {
        let area = centered_size(frame.area(), 56, 7);
        let block = Block::default()
            .title(Span::styled(
                format!(" {title} "),
                Style::default().fg(Color::Cyan),
            ))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan))
            .style(Style::default().bg(Color::Rgb(30, 30, 30)));
        let inner = block.inner(area);
        let [message, buttons] =
            Layout::vertical([Constraint::Length(2), Constraint::Length(2)]).areas(inner);
        let [yes, no] = Layout::horizontal([Constraint::Length(10), Constraint::Length(10)])
            .flex(ratatui::layout::Flex::Center)
            .areas(buttons);

        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        frame.render_widget(
            Paragraph::new(prompt)
                .alignment(Alignment::Center)
                .style(Style::default().fg(Color::White).bg(Color::Rgb(30, 30, 30))),
            message,
        );
        let button_style = Style::default().fg(Color::Gray).bg(Color::Rgb(30, 30, 30));
        let shortcut_style = button_style.add_modifier(Modifier::BOLD);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("[ ", button_style),
                Span::styled("y", shortcut_style),
                Span::styled("es ]", button_style),
            ]))
            .alignment(Alignment::Center),
            yes,
        );
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("[ ", button_style),
                Span::styled("n", shortcut_style),
                Span::styled("o ]", button_style),
            ]))
            .alignment(Alignment::Center),
            no,
        );
    }
}

#[derive(Clone, Copy)]
enum DiffRow {
    Header(u64),
    Line(DiffLinePosition, DiffLineType),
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

fn note_scope(target: &Target) -> String {
    match target {
        Target::File { .. } | Target::Source { range: None, .. } => "File".into(),
        Target::Hunk { .. } => "Whole hunk".into(),
        Target::Lines {
            start, end, side, ..
        } => {
            let side = if *side == Side::Old { "old" } else { "new" };
            if start == end {
                format!("Line {start} · {side}")
            } else {
                format!("Lines {start}–{end} · {side}")
            }
        }
        Target::Source {
            range: Some((start, end)),
            ..
        } => {
            if start == end {
                format!("Line {start}")
            } else {
                format!("Lines {start}–{end}")
            }
        }
    }
}

const COMMENT_CARD_MAX_WIDTH: usize = 96;
const COMMENT_EDITOR_BG: Color = Color::Reset;
const COMMENT_SAVED_BG: Color = Color::Reset;
const COMMENT_TEXT: Color = Color::Rgb(225, 232, 240);
const COMMENT_MUTED: Color = Color::Rgb(151, 169, 189);
const COMMENT_SAVED_BORDER: Color = Color::Rgb(74, 90, 108);

fn comment_heading(target: &Target) -> String {
    match target {
        Target::File { .. } | Target::Source { range: None, .. } => "Comment on this file".into(),
        Target::Hunk { .. } => "Comment on this hunk".into(),
        Target::Lines {
            start, end, side, ..
        } => {
            let old = if *side == Side::Old { "old " } else { "" };
            if start == end {
                format!("Comment on {old}line {start}")
            } else {
                format!("Comment on {old}lines {start}–{end}")
            }
        }
        Target::Source {
            range: Some((start, end)),
            ..
        } => {
            if start == end {
                format!("Comment on line {start}")
            } else {
                format!("Comment on lines {start}–{end}")
            }
        }
    }
}

fn comment_card_dimensions(width: usize) -> (usize, usize, usize) {
    let indent = if width >= 20 { 2 } else { 0 };
    let card = width.saturating_sub(indent).min(COMMENT_CARD_MAX_WIDTH);
    let content = match card {
        0..=2 => card,
        3..=5 => card - 2,
        _ => card - 4,
    };
    (indent, card, content)
}

/// Wrap a bounded portion of a comment. These are content rows; the card owns
/// borders and padding so every edge remains aligned at narrow terminal widths.
fn comment_lines(text: &str, width: usize, max_rows: usize) -> (Vec<Line<'static>>, bool) {
    if max_rows == 0 || width == 0 {
        return (Vec::new(), !text.is_empty());
    }
    let mut rows = Vec::new();
    let mut row = String::new();
    let mut used = 0;
    let character_budget = width.saturating_mul(max_rows).saturating_mul(4).max(1);
    for (index, ch) in text.chars().enumerate() {
        if index >= character_budget {
            if rows.len() < max_rows {
                rows.push(Line::raw(row));
            }
            return (rows, true);
        }
        let mut ch = if ch == '\n' || !ch.is_control() {
            ch
        } else {
            ' '
        };
        let mut columns = ch.width().unwrap_or(0);
        if columns > width {
            ch = '�';
            columns = 1;
        }
        if ch == '\n' || used + columns > width {
            rows.push(Line::raw(row));
            if rows.len() >= max_rows {
                return (rows, true);
            }
            row = String::new();
            used = 0;
            if ch == '\n' {
                continue;
            }
        }
        row.push(ch);
        used += columns;
    }
    if rows.len() < max_rows {
        rows.push(Line::raw(row));
    }
    (rows, false)
}

fn comment_card_edge(
    label: &str,
    indent: usize,
    width: usize,
    top: bool,
    border: Color,
    background: Color,
    label_color: Color,
) -> Line<'static> {
    let frame = Style::default().fg(border).bg(background);
    let mut spans = vec![Span::raw(" ".repeat(indent))];
    if width < 2 {
        spans.push(Span::styled("─".repeat(width), frame));
        return Line::from(spans);
    }
    let inside = width - 2;
    let label = if label.is_empty() || inside < 4 {
        String::new()
    } else {
        format!(" {} ", chrome::fit(label, inside - 2))
    };
    let fill = inside.saturating_sub(UnicodeWidthStr::width(label.as_str()));
    spans.push(Span::styled(if top { "╭" } else { "╰" }, frame));
    if !label.is_empty() {
        spans.push(Span::styled(
            label,
            Style::default().fg(label_color).bg(background),
        ));
    }
    spans.push(Span::styled("─".repeat(fill), frame));
    spans.push(Span::styled(if top { "╮" } else { "╯" }, frame));
    Line::from(spans)
}

fn comment_card_row(
    body: Line<'static>,
    indent: usize,
    width: usize,
    border: Color,
    background: Color,
) -> Line<'static> {
    let frame = Style::default().fg(border).bg(background);
    let text_style = Style::default()
        .fg(COMMENT_TEXT)
        .bg(background)
        .patch(body.style);
    let padding = usize::from(width >= 6);
    let content_width = match width {
        0..=2 => width,
        _ => width - 2 - padding * 2,
    };
    let mut spans = vec![Span::raw(" ".repeat(indent))];
    if width >= 3 {
        spans.push(Span::styled("│", frame));
    }
    if padding > 0 {
        spans.push(Span::styled(" ", text_style));
    }
    let used = body.width().min(content_width);
    for span in body.spans {
        spans.push(Span::styled(span.content, text_style.patch(span.style)));
    }
    spans.push(Span::styled(
        " ".repeat(content_width.saturating_sub(used) + padding),
        text_style,
    ));
    if width >= 3 {
        spans.push(Span::styled("│", frame));
    }
    Line::from(spans)
}

fn comment_actions(content_width: usize) -> &'static str {
    if content_width >= 45 {
        "Enter save · Shift-Enter newline · Esc cancel"
    } else if content_width >= 23 {
        "Enter save · Esc cancel"
    } else if content_width >= 10 {
        "Enter save"
    } else {
        ""
    }
}

fn note_editor_projection(
    editor: &NoteEditor,
    width: usize,
    height: usize,
) -> (Vec<Line<'static>>, usize) {
    if width == 0 || height == 0 {
        return (Vec::new(), 0);
    }
    let (indent, card_width, content_width) = comment_card_dimensions(width);
    let card_height = (height.saturating_sub(height / 2) + 1)
        .clamp(3, 12)
        .min(height);
    let framed = card_width >= 3 && card_height >= 3;
    let error_height = usize::from(editor.error.is_some() && card_height >= 4);
    let max_body = card_height
        .saturating_sub(if framed { 2 } else { 0 })
        .saturating_sub(error_height)
        .max(1);
    let min_body = max_body.min(3);
    let cursor = editor.cursor.min(editor.text.len());
    let budget = content_width.saturating_mul(max_body + 1).max(1);
    let mut start = cursor;
    let mut line_breaks = 0;
    for (index, ch) in editor.text[..cursor].char_indices().rev().take(budget) {
        if ch == '\n' {
            line_breaks += 1;
        }
        if line_breaks >= max_body {
            break;
        }
        start = index;
    }
    let mut end = cursor;
    line_breaks = 0;
    for (index, ch) in editor.text[cursor..].char_indices().take(budget) {
        if ch == '\n' {
            line_breaks += 1;
        }
        if line_breaks >= max_body {
            break;
        }
        end = cursor + index + ch.len_utf8();
    }
    let prefix = format!("{}▏", &editor.text[start..cursor]);
    let text = format!("{prefix}{}", &editor.text[cursor..end]);
    let prefix_rows = comment_lines(&prefix, content_width, budget + 1).0;
    let cursor_row = prefix_rows.len().saturating_sub(1);
    let cursor_byte = prefix_rows
        .last()
        .and_then(|line| line.spans.first())
        .map_or(0, |span| span.content.len().saturating_sub('▏'.len_utf8()));
    let mut body = comment_lines(&text, content_width, budget.saturating_mul(2) + 1).0;
    if let Some(row) = body.get_mut(cursor_row) {
        let text = row
            .spans
            .first()
            .map(|span| span.content.to_string())
            .unwrap_or_default();
        if text
            .get(cursor_byte..)
            .is_some_and(|text| text.starts_with('▏'))
        {
            *row = Line::from(vec![
                Span::raw(text[..cursor_byte].to_owned()),
                Span::styled(
                    "▏",
                    Style::default()
                        .fg(Color::Rgb(10, 24, 34))
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(text[cursor_byte + '▏'.len_utf8()..].to_owned()),
            ]);
        }
    }
    if editor.text.is_empty() {
        let placeholder = chrome::fit("Write a comment…", content_width.saturating_sub(1));
        if let Some(row) = body.first_mut() {
            row.spans.push(Span::styled(
                placeholder,
                Style::default()
                    .fg(COMMENT_MUTED)
                    .add_modifier(Modifier::ITALIC),
            ));
        }
    }
    let offset = cursor_row.saturating_sub(max_body / 2);
    let visible_cursor = cursor_row.saturating_sub(offset);
    let mut visible = body
        .into_iter()
        .skip(offset)
        .take(max_body)
        .collect::<Vec<_>>();
    let body_height = visible.len().max(min_body);
    while visible.len() < body_height {
        visible.push(Line::raw(""));
    }
    let mut rows = Vec::new();
    if framed {
        let heading = format!(
            "{}{}",
            comment_heading(&editor.target),
            if start > 0 || offset > 0 { " ↑" } else { "" }
        );
        rows.push(comment_card_edge(
            &heading,
            indent,
            card_width,
            true,
            Color::Cyan,
            COMMENT_EDITOR_BG,
            COMMENT_TEXT,
        ));
    }
    let cursor_row = rows.len() + visible_cursor;
    for row in visible {
        rows.push(comment_card_row(
            row,
            indent,
            card_width,
            Color::Cyan,
            COMMENT_EDITOR_BG,
        ));
    }
    if error_height > 0
        && let Some(error) = &editor.error
    {
        let error = chrome::fit(
            &error
                .chars()
                .take(content_width.saturating_mul(2))
                .collect::<String>(),
            content_width,
        );
        rows.push(comment_card_row(
            Line::styled(error, Style::default().fg(Color::LightRed)),
            indent,
            card_width,
            Color::Cyan,
            COMMENT_EDITOR_BG,
        ));
    }
    if framed {
        let footer = if error_height == 0 {
            editor
                .error
                .as_deref()
                .unwrap_or_else(|| comment_actions(content_width))
        } else {
            comment_actions(content_width)
        };
        rows.push(comment_card_edge(
            footer,
            indent,
            card_width,
            false,
            Color::Cyan,
            COMMENT_EDITOR_BG,
            if editor.error.is_some() && error_height == 0 {
                Color::LightRed
            } else {
                COMMENT_MUTED
            },
        ));
    }
    (rows, cursor_row)
}

fn note_editor_lines(editor: &NoteEditor, width: usize, height: usize) -> Vec<Line<'static>> {
    note_editor_projection(editor, width, height).0
}

fn note_editor_cursor_row(editor: &NoteEditor, width: usize, height: usize) -> usize {
    note_editor_projection(editor, width, height).1
}

fn note_lines(note: &crate::review::Note, width: usize, height: usize) -> Vec<Line<'static>> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let (indent, card_width, content_width) = comment_card_dimensions(width);
    let card_height = (height / 2 + 1).clamp(3, 10).min(height);
    let framed = card_width >= 3 && card_height >= 3;
    let (body, clipped) = comment_lines(
        &note.text,
        content_width,
        card_height
            .saturating_sub(if framed { 2 } else { 0 })
            .max(1),
    );
    let stale = note.stale || note.anchor.as_ref().is_some_and(|anchor| anchor.stale);
    let mut rows = Vec::new();
    if framed {
        let heading = if stale {
            format!("Stale · {}", comment_heading(&note.target))
        } else {
            comment_heading(&note.target)
        };
        rows.push(comment_card_edge(
            &heading,
            indent,
            card_width,
            true,
            COMMENT_SAVED_BORDER,
            COMMENT_SAVED_BG,
            if stale { Color::Yellow } else { COMMENT_MUTED },
        ));
    }
    for row in body {
        rows.push(comment_card_row(
            row,
            indent,
            card_width,
            COMMENT_SAVED_BORDER,
            COMMENT_SAVED_BG,
        ));
    }
    if framed {
        rows.push(comment_card_edge(
            if clipped { "… e to read more" } else { "" },
            indent,
            card_width,
            false,
            COMMENT_SAVED_BORDER,
            COMMENT_SAVED_BG,
            COMMENT_MUTED,
        ));
    }
    rows
}

#[cfg(test)]
#[path = "comment_render_tests.rs"]
mod comment_render_tests;

const DIFF_ADD_BG: Color = Color::Rgb(35, 50, 40);
const DIFF_ADD_GUTTER_BG: Color = Color::Rgb(40, 80, 50);
const DIFF_ADD_WORD_BG: Color = Color::Rgb(40, 85, 55);
const DIFF_DELETE_BG: Color = Color::Rgb(50, 35, 35);
const DIFF_DELETE_GUTTER_BG: Color = Color::Rgb(80, 40, 40);
const DIFF_DELETE_WORD_BG: Color = Color::Rgb(100, 50, 50);
const DIFF_HUNK_BG: Color = Color::Rgb(35, 35, 55);

fn prepare_emphasis(diff: &FileDiff) -> Vec<Vec<(usize, usize)>> {
    let mut result = Vec::new();
    for hunk in &diff.hunks {
        let offset = result.len();
        result.resize(offset + hunk.lines.len(), Vec::new());
        let mut index = 0;
        while index < hunk.lines.len() {
            if hunk.lines[index].line_type != DiffLineType::Delete {
                index += 1;
                continue;
            }
            let delete_start = index;
            while index < hunk.lines.len() && hunk.lines[index].line_type == DiffLineType::Delete {
                index += 1;
            }
            let delete_end = index;
            let add_start = index;
            while index < hunk.lines.len() && hunk.lines[index].line_type == DiffLineType::Add {
                index += 1;
            }
            for pair in 0..(delete_end - delete_start).min(index - add_start) {
                let delete = delete_start + pair;
                let add = add_start + pair;
                let (deleted, added) =
                    changed_word_ranges(&hunk.lines[delete].content, &hunk.lines[add].content);
                result[offset + delete] = deleted;
                result[offset + add] = added;
            }
        }
    }
    result
}

type WordRanges = Vec<(usize, usize)>;

fn source_line(index: usize) -> u32 {
    u32::try_from(index.saturating_add(1)).unwrap_or(u32::MAX)
}

fn changed_word_ranges(old: &str, new: &str) -> (WordRanges, WordRanges) {
    const SIMILARITY_DENOMINATOR: usize = 5;
    let diff = TextDiff::configure().diff_words(old, new);
    let (mut deleted, mut added, mut old_at, mut new_at, mut unchanged) =
        (Vec::new(), Vec::new(), 0, 0, 0);
    for change in diff.iter_all_changes() {
        let len = change.value().len();
        match change.tag() {
            ChangeTag::Equal => {
                if change
                    .value()
                    .chars()
                    .any(|character| !character.is_whitespace())
                {
                    unchanged += change.value().trim().len();
                }
                old_at += len;
                new_at += len;
            }
            ChangeTag::Delete => {
                deleted.push((old_at, old_at + len));
                old_at += len;
            }
            ChangeTag::Insert => {
                added.push((new_at, new_at + len));
                new_at += len;
            }
        }
    }
    let total = old.trim().len().max(new.trim().len());
    if total == 0 || unchanged < total.div_ceil(SIMILARITY_DENOMINATOR) {
        (Vec::new(), Vec::new())
    } else {
        (deleted, added)
    }
}

fn hunk_header_line(content: &str, width: usize, selected: bool) -> Line<'_> {
    let base = Style::default().bg(if selected {
        chrome::selection_style(true).bg.unwrap_or(DIFF_HUNK_BG)
    } else {
        DIFF_HUNK_BG
    });
    let mut spans = vec![Span::styled("           ", base)];
    for token in content.split_inclusive(' ') {
        let style = if token.starts_with('-') {
            base.fg(Color::Rgb(220, 130, 130))
        } else if token.starts_with('+') {
            base.fg(Color::Rgb(140, 210, 160))
        } else if token.starts_with("@@") {
            base.fg(if selected {
                Color::Yellow
            } else {
                Color::Rgb(100, 170, 230)
            })
            .add_modifier(Modifier::BOLD)
        } else {
            base.fg(Color::Gray)
        };
        spans.push(Span::styled(token, style));
    }
    let used = 11 + content.trim_end_matches(['\r', '\n']).chars().count();
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), base));
    }
    Line::from(spans)
}

fn diff_line<'a>(
    line: &'a asyncgit::DiffLine,
    syntax: &'a [StyledSpan],
    emphasis: &[(usize, usize)],
    width: usize,
    horizontal: usize,
    selected: bool,
) -> Line<'a> {
    if line.line_type == DiffLineType::Header {
        return hunk_header_line(&line.content, width, selected);
    }
    let old = line
        .position
        .old_lineno
        .map_or(String::new(), |number| number.to_string());
    let new = line
        .position
        .new_lineno
        .map_or(String::new(), |number| number.to_string());
    let background = if selected {
        chrome::selection_style(true).bg.unwrap_or(Color::DarkGray)
    } else {
        match line.line_type {
            DiffLineType::Add => DIFF_ADD_BG,
            DiffLineType::Delete => DIFF_DELETE_BG,
            DiffLineType::Header => DIFF_HUNK_BG,
            DiffLineType::None => Color::Reset,
        }
    };
    let mut gutter_style = Style::default()
        .fg(match line.line_type {
            DiffLineType::Add => Color::Rgb(140, 200, 160),
            DiffLineType::Delete => Color::Rgb(200, 140, 140),
            DiffLineType::Header => Color::Rgb(86, 156, 214),
            DiffLineType::None if selected => Color::Yellow,
            DiffLineType::None => Color::DarkGray,
        })
        .bg(match line.line_type {
            DiffLineType::Add => DIFF_ADD_GUTTER_BG,
            DiffLineType::Delete => DIFF_DELETE_GUTTER_BG,
            _ => background,
        });
    if selected {
        gutter_style = gutter_style
            .bg(background)
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
    }
    let gutter = format!("{old:>4} {new:>4}  ");
    let content = line.content.as_ref();
    let mut content_spans = Vec::new();
    let mut cuts = vec![0, content.len()];
    cuts.extend(syntax.iter().flat_map(|span| [span.start, span.end]));
    cuts.extend(emphasis.iter().flat_map(|&(start, end)| [start, end]));
    cuts.retain(|offset| *offset <= content.len() && content.is_char_boundary(*offset));
    cuts.sort_unstable();
    cuts.dedup();
    for range in cuts.windows(2) {
        let (start, end) = (range[0], range[1]);
        if start == end {
            continue;
        }
        let mut style = syntax
            .iter()
            .find(|span| span.start <= start && end <= span.end)
            .map_or_else(
                || Style::default().bg(background),
                |span| syntax_style(span.style, background),
            );
        if emphasis
            .iter()
            .any(|&(from, to)| from <= start && end <= to)
        {
            style = style
                .bg(match line.line_type {
                    DiffLineType::Add => DIFF_ADD_WORD_BG,
                    DiffLineType::Delete => DIFF_DELETE_WORD_BG,
                    _ => background,
                })
                .add_modifier(Modifier::BOLD);
        }
        content_spans.push(Span::styled(&content[start..end], style));
    }
    let code_width = width.saturating_sub(UnicodeWidthStr::width(gutter.as_str()));
    let mut spans = vec![Span::styled(gutter, gutter_style)];
    let mut visible = clip_spans(content_spans, horizontal, code_width);
    let used = visible
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum::<usize>();
    spans.append(&mut visible);
    if used < code_width {
        spans.push(Span::styled(
            " ".repeat(code_width - used),
            Style::default().bg(background),
        ));
    }
    Line::from(spans)
}

fn clip_spans(spans: Vec<Span<'_>>, mut skip: usize, width: usize) -> Vec<Span<'_>> {
    let mut remaining = width;
    let mut result = Vec::new();
    for span in spans {
        if remaining == 0 {
            break;
        }
        let mut text = String::new();
        for character in span.content.chars() {
            let columns = UnicodeWidthChar::width(character).unwrap_or(0);
            if skip >= columns {
                skip -= columns;
                continue;
            }
            if skip > 0 {
                skip = 0;
                if remaining > 0 {
                    text.push(' ');
                    remaining -= 1;
                }
                continue;
            }
            if columns > remaining {
                break;
            }
            text.push(character);
            remaining -= columns;
        }
        if !text.is_empty() {
            result.push(Span::styled(text, span.style));
        }
    }
    result
}

fn syntax_style(style: SyntaxStyle, background: Color) -> Style {
    let mut out = Style::default().bg(background);
    if let Some((r, g, b)) = style.foreground {
        out = out.fg(Color::Rgb(r, g, b));
    }
    if style.bold {
        out = out.add_modifier(Modifier::BOLD);
    }
    if style.italic {
        out = out.add_modifier(Modifier::ITALIC);
    }
    if style.underline {
        out = out.add_modifier(Modifier::UNDERLINED);
    }
    if style.crossed_out {
        out = out.add_modifier(Modifier::CROSSED_OUT);
    }
    if style.dim {
        out = out.add_modifier(Modifier::DIM);
    }
    out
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{Runtime, input_message};
    use std::ops::{Deref, DerefMut};

    pub(super) struct TestApp {
        state: App,
        pub(in crate::app) runtime: Runtime,
    }

    impl TestApp {
        pub(super) fn new(
            root: PathBuf,
            view: View,
            ratio: u16,
            editor: Option<String>,
            clipboard: Option<String>,
        ) -> Self {
            let mut app = Self {
                state: App::new(root.clone(), view, ratio, editor, clipboard, Instant::now()),
                runtime: Runtime::start(root),
            };
            app.dispatch(Message::Start);
            app
        }

        fn dispatch(&mut self, message: Message) -> bool {
            self.runtime.dispatch(&mut self.state, message).unwrap()
        }

        pub(super) fn handle(&mut self, event: Event) -> bool {
            input_message(event).is_some_and(|message| self.dispatch(message))
        }

        pub(super) fn complete(&mut self, completion: Completion) {
            self.dispatch(Message::Repository(RepositoryMessage::Completed(
                completion,
            )));
        }

        pub(super) fn handle_key(&mut self, key: KeyEvent) -> bool {
            let changed = self.state.handle_key(key);
            self.flush();
            changed
        }

        fn handle_history_diff_key(&mut self, key: KeyEvent) -> bool {
            let changed = self.state.handle_history_diff_key(key);
            self.flush();
            changed
        }

        fn request_history(&mut self) {
            self.state.request_history();
            self.flush();
        }

        pub(super) fn copy_review(&mut self) {
            self.state.copy_review();
            self.flush();
            self.complete_clipboard();
        }

        pub(super) fn complete_clipboard(&mut self) {
            self.flush();
            let reply = self
                .runtime
                .clipboard_replies
                .recv_timeout(Duration::from_secs(2))
                .unwrap();
            self.dispatch(Message::External(reply));
        }

        fn flush(&mut self) {
            let effects = self.state.take_effects();
            self.runtime.run_effects(&mut self.state, effects).unwrap();
            self.state.repository_slots = self.runtime.available_repository_slots();
        }
    }

    impl Deref for TestApp {
        type Target = App;
        fn deref(&self) -> &App {
            &self.state
        }
    }

    impl DerefMut for TestApp {
        fn deref_mut(&mut self) -> &mut App {
            &mut self.state
        }
    }

    #[test]
    fn refresh_emits_effects_without_opening_the_repository() {
        let now = Instant::now();
        let metrics = RenderMetrics::default();
        let mut state = App::new(
            PathBuf::from("not-opened"),
            View::Files,
            30,
            None,
            None,
            now,
        );
        let startup = state.update(Message::Start, now, 1, metrics);
        assert!(startup.changed);
        assert!(
            matches!(startup.effects.as_slice(), [Effect::Files(request), Effect::Repository(Command::Refresh { generation: 1 })] if request.revision == 1)
        );
        assert!(state.status_refresh_in_flight);
        let idle = state.update(Message::Tick, now, 1, metrics);
        assert!(!idle.changed);
        assert!(idle.effects.is_empty());
    }

    #[test]
    fn empty_status_renders_without_workers() {
        let app = App::new(
            PathBuf::from("not-opened"),
            View::Status,
            30,
            None,
            None,
            Instant::now(),
        );
        let mut rendered = RenderState::default();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 12)).unwrap();
        terminal
            .draw(|frame| app.draw(frame, &mut rendered))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert!(text.contains("Status [1]"));
        assert!(text.contains("Unstaged · 0"));
        assert!(text.contains("Staged · 0"));
        assert!(rendered.metrics.staged_height.is_some());
        assert!(app.staged_tree.window_height.is_none());
    }

    pub(super) fn history_app(count: usize) -> (tempfile::TempDir, TestApp) {
        let temp = tempfile::tempdir().expect("temporary repository");
        let repository = git2::Repository::init(temp.path()).expect("repository");
        let tree_id = repository
            .treebuilder(None)
            .expect("tree builder")
            .write()
            .expect("empty tree");
        let tree = repository.find_tree(tree_id).expect("tree");
        let mut parent = None;
        for index in 0..count {
            let signature = git2::Signature::new(
                "Test",
                "test@example.com",
                &git2::Time::new(i64::try_from(index).unwrap(), 0),
            )
            .expect("signature");
            let parents = parent.iter().collect::<Vec<_>>();
            let id = repository
                .commit(
                    None,
                    &signature,
                    &signature,
                    &format!("commit {index}"),
                    &tree,
                    &parents,
                )
                .expect("commit");
            parent = Some(repository.find_commit(id).expect("parent"));
        }
        if let Some(parent) = parent {
            repository
                .reference("refs/heads/main", parent.id(), true, "fixture")
                .expect("branch");
            repository.set_head("refs/heads/main").expect("head");
        }
        let mut app = TestApp::new(temp.path().to_path_buf(), View::Status, 30, None, None);
        app.request_history();
        (temp, app)
    }

    fn complete_history_page(app: &mut TestApp) {
        loop {
            let completion = app
                .runtime
                .repository
                .completions
                .recv_timeout(Duration::from_secs(10))
                .expect("history completion");
            if matches!(completion, Completion::History { .. }) {
                assert!(matches!(
                    &completion,
                    Completion::History { page: Ok(_), .. }
                ));
                app.complete(completion);
                return;
            }
        }
    }

    #[test]
    fn history_appends_pages_rejects_stale_results_and_stops_at_exhaustion() {
        let (_temp, mut app) = history_app(201);
        complete_history_page(&mut app);
        assert_eq!(app.history.len(), 200);
        let first = app.history[0].id.clone();
        let graph = app.history_graph.clone();
        app.history_selected = 120;
        let selected = app.history[120].id.clone();
        let cursor = app.history_cursor;
        assert!(cursor.is_some());
        app.request_history();
        for (generation, cursor) in [(app.generation - 1, cursor), (app.generation, None)] {
            app.complete(Completion::History {
                generation,
                cursor,
                page: Ok(crate::repository::HistoryPage {
                    entries: Vec::new(),
                    next: None,
                }),
            });
            assert!(app.history_loading);
            assert_eq!(app.history.len(), 200);
        }
        complete_history_page(&mut app);
        assert_eq!(app.history.len(), 201);
        assert_eq!(app.history[0].id, first);
        assert_eq!(app.history[app.history_selected].id, selected);
        assert_eq!(&app.history_graph[..200], graph.as_slice());
        assert!(app.history_exhausted);
        app.history_matches = vec!["missing search result".into()];
        app.select_history_match();
        app.request_history();
        assert!(!app.history_loading);
    }

    #[test]
    fn history_refresh_restores_selection_beyond_the_first_page() {
        let (_temp, mut app) = history_app(201);
        complete_history_page(&mut app);
        app.request_history();
        complete_history_page(&mut app);
        app.history_selected = 200;
        let selected = app.history[200].id.clone();
        let generation = app.generation;
        assert!(app.request_status_refresh());
        app.request_history();
        app.complete(Completion::History {
            generation,
            cursor: None,
            page: Ok(crate::repository::HistoryPage {
                entries: Vec::new(),
                next: None,
            }),
        });
        assert!(app.history_loading);
        complete_history_page(&mut app);
        assert_eq!(app.history.len(), 200);
        assert!(app.history_loading);
        complete_history_page(&mut app);
        assert_eq!(app.history_selected, 200);
        assert_eq!(app.history[app.history_selected].id, selected);
        assert!(app.history_restore.is_none());
    }

    #[test]
    fn history_search_loads_pages_until_the_target_is_found() {
        let (_temp, mut app) = history_app(201);
        complete_history_page(&mut app);
        let root = git2::Repository::open(&app.root).expect("repository");
        let mut walk = root.revwalk().expect("walk");
        walk.push_head().expect("head");
        let target = walk
            .last()
            .expect("root commit")
            .expect("commit id")
            .to_string();
        app.history_query = "commit 0".into();
        app.history_matches = vec![target.clone()];
        app.select_history_match();
        app.flush();
        assert!(app.history_loading);
        complete_history_page(&mut app);
        assert_eq!(app.history[app.history_selected].id, target);
        assert!(!app.history_loading);
    }

    #[test]
    fn open_missing_worktree_file_does_not_toggle_fullscreen_or_create_file() {
        let (temp, mut app) = history_app(0);
        app.view = View::History;
        app.diff_key = Some(DiffKey {
            path: "commit:deleted.rs".into(),
            staged: false,
        });
        app.history_diff = Some(("commit".into(), "deleted.rs".into()));
        assert!(app.handle_history_diff_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE)));
        assert!(!app.diff_fullscreen);
        assert!(!temp.path().join("deleted.rs").exists());
        assert_eq!(
            app.message.as_deref(),
            Some("working-tree file is unavailable: deleted.rs")
        );
    }

    #[test]
    fn status_diff_l_opens_fullscreen_and_escape_returns_to_tree() {
        let (_temp, mut app) = history_app(0);
        app.focus = Focus::Diff;
        assert!(app.handle(Event::Key(KeyEvent::new(
            KeyCode::Char('l'),
            KeyModifiers::NONE
        ))));
        assert!(app.diff_fullscreen);
        assert!(app.handle(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))));
        assert!(!app.diff_fullscreen);
        assert_eq!(app.focus, Focus::Unstaged);
    }

    #[test]
    fn commit_dates_are_formatted_as_iso_dates() {
        assert_eq!(format_commit_date(1_788_385_711, 0), "2026-09-02");
        assert_eq!(format_commit_date(0, 0), "1970-01-01");
        assert_eq!(format_commit_date(0, -60), "1969-12-31");
    }

    #[test]
    fn viewport_projection_stays_bounded() {
        assert_eq!(viewport_start(500, 1_000, 20), 490);
        assert_eq!(viewport_start(999, 1_000, 20), 980);
    }

    #[test]
    fn release_events_do_not_change_view() {
        let root = std::env::current_dir().expect("cwd");
        let mut app = TestApp::new(root, View::Status, 30, None, None);
        let event = Event::Key(KeyEvent::new_with_kind(
            KeyCode::Char('2'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ));
        assert!(!app.handle(event));
        assert_eq!(app.view, View::Status);
    }

    #[test]
    fn stale_status_is_ignored_and_current_status_preserves_path_selection() {
        let temp = tempfile::tempdir().expect("temporary repository");
        git2::Repository::init(temp.path()).expect("initialize repository");
        let mut app = TestApp::new(temp.path().to_path_buf(), View::Status, 30, None, None);
        app.generation = 5;
        app.unstaged = vec![status("alpha"), status("beta")];
        let paths = app
            .state
            .unstaged
            .iter()
            .map(|item| Path::new(&item.path))
            .collect::<Vec<_>>();
        app.state
            .unstaged_tree
            .update(&paths)
            .expect("build initial tree");
        app.unstaged_tree.select_file(Path::new("beta"));

        app.complete(Completion::Status {
            generation: 4,
            unstaged: vec![status("stale")],
            staged: Vec::new(),
            renames: Vec::new(),
        });
        assert_eq!(
            app.state
                .unstaged_tree
                .selected_file()
                .expect("selected file")
                .full_path_str(),
            "beta"
        );

        app.complete(Completion::Status {
            generation: 5,
            unstaged: vec![status("gamma"), status("beta")],
            staged: Vec::new(),
            renames: Vec::new(),
        });
        assert_eq!(
            app.state
                .unstaged_tree
                .selected_file()
                .expect("selected file")
                .full_path_str(),
            "beta"
        );
    }

    #[test]
    fn operation_output_is_sanitized_and_bounded() {
        let temp = tempfile::tempdir().expect("temporary repository");
        git2::Repository::init(temp.path()).expect("initialize repository");
        let mut app = TestApp::new(temp.path().to_path_buf(), View::Status, 30, None, None);
        app.operation = Some(OperationState {
            kind: OperationKind::Fetch,
            started: Instant::now(),
            output: Vec::new(),
            drawer_open: false,
            scroll: 0,
            active: true,
            ansi_escape: false,
        });

        app.append_operation_output(b"plain\x1b[31mred\x1b[0m\0\n");
        assert_eq!(
            app.operation.as_ref().expect("operation").output,
            b"plainred\n"
        );

        app.append_operation_output(&vec![b'x'; OPERATION_OUTPUT_LIMIT + 64]);
        assert_eq!(
            app.operation.as_ref().expect("operation").output.len(),
            OPERATION_OUTPUT_LIMIT,
        );
    }

    fn revert_editor_app() -> (tempfile::TempDir, TestApp) {
        let temp = tempfile::tempdir().expect("temporary repository");
        let repository = git2::Repository::init(temp.path()).expect("repository");
        let signature = git2::Signature::now("Test", "test@example.com").unwrap();
        for content in ["before\n", "after\n"] {
            std::fs::write(temp.path().join("file.txt"), content).unwrap();
            let mut index = repository.index().unwrap();
            index.add_path(Path::new("file.txt")).unwrap();
            index.write().unwrap();
            let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
            let parent = repository
                .head()
                .ok()
                .and_then(|head| head.peel_to_commit().ok());
            let parents = parent.iter().collect::<Vec<_>>();
            repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    content.trim(),
                    &tree,
                    &parents,
                )
                .unwrap();
        }
        let head = repository.head().unwrap().peel_to_commit().unwrap();
        repository.revert(&head, None).expect("prepare revert");
        let mut app = TestApp::new(temp.path().to_path_buf(), View::Status, 30, None, None);
        loop {
            let completion = app
                .runtime
                .repository
                .completions
                .recv_timeout(Duration::from_secs(10))
                .expect("initial status");
            let status_ready = matches!(completion, Completion::Status { .. });
            app.complete(completion);
            if status_ready {
                break;
            }
        }
        app.editor = Some(CommitEditor {
            kind: CommitKind::Revert,
            message: "Revert after".into(),
        });
        (temp, app)
    }

    #[test]
    fn revert_editor_escape_requires_confirmation_and_cancel_preserves_edits() {
        for cancel in [KeyCode::Esc, KeyCode::Char('n')] {
            let (temp, mut app) = revert_editor_app();
            std::fs::write(temp.path().join("file.txt"), "additional edit\n").unwrap();
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
            assert!(matches!(
                app.confirmation
                    .as_ref()
                    .map(|confirmation| &confirmation.action),
                Some(ConfirmAction::AbortRevert)
            ));
            assert!(app.editor.is_some());
            assert!(!app.busy);
            app.handle_key(KeyEvent::new(cancel, KeyModifiers::NONE));
            assert!(app.confirmation.is_none());
            assert_eq!(app.editor.as_ref().unwrap().message, "Revert after");
            drop(app);
            assert_eq!(
                std::fs::read_to_string(temp.path().join("file.txt")).unwrap(),
                "additional edit\n"
            );
            assert_eq!(
                git2::Repository::open(temp.path()).unwrap().state(),
                git2::RepositoryState::Revert
            );
        }
    }

    #[test]
    fn revert_editor_confirmed_abort_restores_head_and_clears_state() {
        let (temp, mut app) = revert_editor_app();
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(app.editor.is_none());
        assert!(app.busy);
        loop {
            let completion = app
                .runtime
                .repository
                .completions
                .recv_timeout(Duration::from_secs(10))
                .expect("abort completion");
            if let Completion::Mutation { result, reworded } = completion {
                assert!(result.is_ok(), "{result:?}");
                app.complete(Completion::Mutation { result, reworded });
                break;
            }
        }
        assert!(app.confirmation.is_none());
        assert_eq!(
            std::fs::read_to_string(temp.path().join("file.txt")).unwrap(),
            "after\n"
        );
        assert_eq!(
            git2::Repository::open(temp.path()).unwrap().state(),
            git2::RepositoryState::Clean
        );
    }

    #[test]
    fn revert_editor_cannot_abort_while_mutation_or_operation_is_active() {
        let (temp, mut app) = revert_editor_app();
        app.busy = true;
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.confirmation.is_none());
        assert!(app.editor.is_some());
        app.busy = false;
        app.operation = Some(OperationState {
            kind: OperationKind::Commit,
            started: Instant::now(),
            output: Vec::new(),
            drawer_open: false,
            scroll: 0,
            active: true,
            ansi_escape: false,
        });
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.confirmation.is_none());
        assert!(app.editor.is_some());
        assert!(app.commit_editor_hidden);
        app.complete(Completion::OperationFinished {
            kind: OperationKind::Commit,
            result: Err(rootcause::Report::new(
                crate::repository::RepositoryError::Operation("hook rejected commit"),
            )),
        });
        while app.status_refresh_in_flight {
            let completion = app
                .runtime
                .repository
                .completions
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            app.complete(completion);
        }
        assert!(!app.commit_editor_hidden);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.busy = true;
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(app.confirmation.is_some());
        assert!(app.editor.is_some());
        drop(app);
        assert_eq!(
            std::fs::read_to_string(temp.path().join("file.txt")).unwrap(),
            "before\n"
        );
        assert_eq!(
            git2::Repository::open(temp.path()).unwrap().state(),
            git2::RepositoryState::Revert
        );
    }

    fn status(path: &str) -> StatusItem {
        StatusItem {
            path: path.into(),
            status: StatusItemType::Modified,
        }
    }
}
