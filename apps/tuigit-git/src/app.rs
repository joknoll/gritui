use asyncgit::{
    FileDiff, StatusItem, StatusItemType,
    sync::diff::{DiffLinePosition, DiffLineType},
};
use crossbeam_channel::TryRecvError;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use filetreelist::{FileTree, MoveSelection};
use serde::{Deserialize, Serialize};
use similar::{ChangeTag, TextDiff};
use std::{path::{Path, PathBuf}, time::{Duration, Instant}};
use tuigit_highlight::{StyledSpan, SyntaxStyle};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::{
    history_graph::{self, Row as HistoryGraphRow},
    repository::{BranchEntry, Command, CommitKind, Completion, DiffKey, HistoryCursor, HistoryEntry, HistoryPage, Mutation, OperationKind, RepositoryWorker, SyntaxTarget},
    review::{self, Anchor, Review, Side, Target},
    watcher::{RefreshScope, RepositoryEvent, RepositoryWatcher},
};

#[path = "files_ui.rs"]
mod files_ui;

const COMPLETION_BATCH: usize = 32;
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
    const ALL: [Self; 4] = [Self::Status, Self::History, Self::Files, Self::Worktrees];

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
}

struct Confirmation {
    title: &'static str,
    prompt: String,
    action: ConfirmAction,
}

enum ConfirmAction {
    Mutation(Mutation),
    PrepareRevert(String),
    CreateBranch { name: String, target: String },
}

struct NoteEditor {
    id: Option<u64>,
    target: Target,
    anchor: Option<Anchor>,
    text: String,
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

pub struct App {
    root: PathBuf,
    clipboard: String,
    external_editor: Option<String>,
    pub view: View,
    pub status_pane_percent: u16,
    pub quit: bool,
    worker: RepositoryWorker,
    files: crate::files::State,
    watcher: RepositoryWatcher,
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
    history_graph_width: usize,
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
    editor: Option<CommitEditor>,
    confirmation: Option<Confirmation>,
    operation: Option<OperationState>,
    review: Review,
    note_editor: Option<NoteEditor>,
    visual_anchor: Option<usize>,
    diff_fullscreen: bool,
    discard_confirmation: bool,
    pending_g: bool,
    pending_hunk_navigation: Option<HunkDirection>,
}

impl App {
    pub fn new(root: PathBuf, view: View, status_pane_percent: u16, editor: Option<String>, clipboard: Option<String>) -> Self {
        let worker = RepositoryWorker::start(root.clone());
        let watcher = RepositoryWatcher::start(root.clone());
        let mut app = Self {
            files: crate::files::State::new(root.clone()),
            root,
            clipboard: clipboard.unwrap_or_else(|| "wl-copy".into()),
            external_editor: editor,
            view,
            status_pane_percent: status_pane_percent.clamp(20, 45),
            quit: false,
            worker,
            watcher,
            generation: 0,
            last_fallback_refresh: Instant::now(),
            pending_refresh: RefreshScope::None,
            status_refresh_in_flight: false,
            unstaged: Vec::new(),
            staged: Vec::new(),
            unstaged_tree: FileTree::default(),
            staged_tree: FileTree::default(),
            history: Vec::new(),
            history_graph: Vec::new(),
            history_graph_width: 1,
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
            editor: None,
            confirmation: None,
            operation: None,
            review: Review::default(),
            note_editor: None,
            visual_anchor: None,
            diff_fullscreen: false,
            discard_confirmation: false,
            pending_g: false,
            pending_hunk_navigation: None,
        };
        app.refresh();
        if view == View::History {
            app.request_history();
            app.request_branches();
        }
        app
    }

    pub fn handle(&mut self, event: Event) -> bool {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.handle_key(key),
            Event::Resize(_, _) => true,
            _ => false,
        }
    }

    pub fn drain_completions(&mut self) -> bool {
        let mut dirty = false;
        for _ in 0..COMPLETION_BATCH {
            match self.worker.completions.try_recv() {
                Ok(completion) => {
                    self.complete(completion);
                    dirty = true;
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        dirty
    }

    pub fn drain_watcher_events(&mut self) -> bool {
        let mut dirty = false;
        for _ in 0..COMPLETION_BATCH {
            match self.watcher.events.try_recv() {
                Ok(RepositoryEvent::Status) => {
                    self.schedule_external_refresh(RefreshScope::Status);
                    dirty = true;
                }
                Ok(RepositoryEvent::History) => {
                    self.schedule_external_refresh(RefreshScope::History);
                    dirty = true;
                }
                Ok(RepositoryEvent::Failure(message)) => {
                    self.message = Some(message);
                    dirty = true;
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        dirty
    }

    pub fn drain_background_events(&mut self) -> bool {
        self.drain_completions() | self.drain_watcher_events() | self.drain_files()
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
                let unstaged_paths = unstaged.iter().map(|item| Path::new(&item.path)).collect::<Vec<_>>();
                let staged_paths = staged.iter().map(|item| Path::new(&item.path)).collect::<Vec<_>>();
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
                self.request_selected_diff();
                self.flush_external_refresh();
                if self.view == View::History && self.history_generation != Some(self.generation) {
                    self.request_history();
                }
            }
            Completion::Status { .. } => {}
            Completion::History { generation, cursor, page }
                if generation == self.generation
                    && self.history_generation == Some(generation)
                    && self.history_loading
                    && cursor == self.history_cursor =>
            {
                self.history_loading = false;
                match page {
                    Ok(page) => self.append_history_page(cursor, page),
                    Err(error) => self.message = Some(format!("loading history: {error}")),
                }
            }
            Completion::History { .. } => {}
            Completion::HistorySearch { generation, query, ids } if generation == self.generation && query == self.history_query => {
                match ids {
                    Ok(ids) => {
                        self.history_matches = ids;
                        self.history_match = 0;
                        self.select_history_match();
                    }
                    Err(error) => self.message = Some(error),
                }
            }
            Completion::HistorySearch { .. } => {}
            Completion::Branches { generation, entries } if generation == self.generation => {
                match entries {
                    Ok(entries) => {
                        let selected = self.branches.get(self.branch_selected).map(|branch| branch.reference.clone());
                        self.branches = entries;
                        self.branch_selected = selected
                            .and_then(|reference| self.branches.iter().position(|branch| branch.reference == reference))
                            .unwrap_or(0)
                            .min(self.branches.len().saturating_sub(1));
                    }
                    Err(error) => self.message = Some(error),
                }
            }
            Completion::Branches { .. } => {}
            Completion::RevertPrepared { result } => {
                self.busy = false;
                match result {
                    Ok(message) => self.editor = Some(CommitEditor { kind: CommitKind::Revert, message }),
                    Err(error) => self.message = Some(error),
                }
            }
            Completion::FileHistoryDiff { generation, id, path, result } => {
                self.complete_file_history_diff(generation, &id, &path, result);
            }
            Completion::HistoryDiff { generation, id, path, result } => {
                if self.view == View::History
                    && generation == self.generation
                    && self.history.get(self.history_selected).is_some_and(|entry| entry.id == id)
                    && self.history_tree.selected_file().is_some_and(|file| file.full_path_str() == path)
                {
                    match result {
                        Ok(diff) => {
                            self.emphasis = prepare_emphasis(&diff);
                            self.diff_max_width = diff.hunks.iter().flat_map(|hunk| &hunk.lines).map(|line| UnicodeWidthStr::width(line.content.as_ref())).max().unwrap_or(0);
                            self.diff = Some(diff);
                            self.syntax.clear();
                            self.diff_key = Some(DiffKey {
                                path: format!("{id}:{path}"),
                                staged: false,
                            });
                            self.history_diff = Some((id, path));
                            self.diff_selected = 0;
                            self.diff_horizontal = 0;
                        }
                        Err(error) => {
                            self.history_diff = None;
                            self.diff = None;
                            self.diff_key = None;
                            self.message = Some(format!("commit diff failed: {error}"));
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
                    self.diff_max_width = diff.hunks.iter().flat_map(|hunk| &hunk.lines).map(|line| UnicodeWidthStr::width(line.content.as_ref())).max().unwrap_or(0);
                    self.diff = Some(diff);
                    self.syntax.clear();
                    self.diff_selected = 0;
                    self.diff_horizontal = 0;
                    let anchors = self.diff.as_ref().into_iter().flat_map(|diff| diff.hunks.iter()).flat_map(|hunk| hunk.lines.iter()).filter_map(|line| {
                        let (side, number) = if line.line_type == DiffLineType::Delete { (Side::Old, line.position.old_lineno) } else { (Side::New, line.position.new_lineno) };
                        number.map(|number| (side, number, line.content.to_string()))
                    }).collect::<Vec<_>>();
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
                SyntaxTarget::History { generation, id, path }
                    if self.view == View::History
                        && generation == self.generation
                        && self.history_diff.as_ref().is_some_and(|current| {
                            current.0 == id && current.1 == path
                        }) =>
                {
                    self.syntax = syntax;
                }
                SyntaxTarget::FileHistory { generation, id, path }
                    if self.files.request.mode == crate::files::Mode::History
                        && generation == self.files.history_diff_revision
                        && self.files.path.as_deref() == Some(path.as_str())
                        && matches!(&self.files.content, crate::files::Content::History(entries)
                            if entries.get(self.files.history_selected).is_some_and(|entry| entry.id == id)) =>
                {
                    self.files.history_syntax = syntax;
                }
                _ => {}
            }
            Completion::DiffUnavailable { generation, key, error } => {
                if self.view == View::Status
                    && generation == self.generation
                    && self.selected_key().as_ref() == Some(&key)
                {
                    self.review.mark_content_unavailable(&key.path);
                    self.diff = None;
                    self.syntax.clear();
                    self.message = Some(error);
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
                self.editor = Some(CommitEditor { kind, message });
            }
            Completion::RewordPrepared { id, message, result } => {
                self.busy = false;
                match result {
                    Ok(()) => {
                        self.confirmation = Some(Confirmation {
                            title: "Rewrite history",
                            prompt: "Dry run succeeded. Reword this commit and rewrite its descendants?".into(),
                            action: ConfirmAction::Mutation(Mutation::Reword { id, message }),
                        });
                    }
                    Err(error) => self.message = Some(error),
                }
            }
            Completion::Mutation { result, reworded } => {
                self.busy = false;
                if result.is_ok() {
                    if let Some(id) = reworded {
                        self.review.mark_commit_stale(&id);
                        self.history_restore = None;
                        self.history_reword_index = Some(self.history_selected);
                    }
                }
                self.message = result.err();
                self.refresh();
                if self.view == View::History {
                    self.request_history();
                    self.request_branches();
                }
            }
            Completion::OperationOutput(output) => self.append_operation_output(&output),
            Completion::OperationFinished { kind, result } => {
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
                        self.message = Some(error.clone());
                    }
                    if kind == OperationKind::Commit && result.is_ok() {
                        self.editor = None;
                    }
                }
                let summary = match result {
                    Ok(()) => format!("{} finished\n", kind.label()),
                    Err(error) => format!("{} failed: {error}\n", kind.label()),
                };
                self.append_operation_output(summary.as_bytes());
                self.refresh();
                if refresh_history {
                    self.request_history();
                }
            }
            Completion::Failure(message) => {
                self.busy = false;
                self.status_refresh_in_flight = false;
                self.message = Some(message);
                self.flush_external_refresh();
            }
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> bool {
        if self.history_input.is_some() {
            return self.handle_history_input_key(key);
        }
        if self.history_actions.is_some() {
            return self.handle_history_action_key(key);
        }
        if self.note_editor.is_some() {
            return self.handle_note_editor_key(key);
        }
        if self.editor.is_some() {
            return self.handle_editor_key(key);
        }
        if self.confirmation.is_some() {
            return self.handle_confirmation_key(key);
        }
        if self.discard_confirmation {
            match key.code {
                KeyCode::Char('y') | KeyCode::Enter => self.quit = true,
                KeyCode::Char('n') | KeyCode::Esc => self.discard_confirmation = false,
                _ => return false,
            }
            return true;
        }
        if key.code == KeyCode::Char('r') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.review.redo();
            return true;
        }

        if key.code == KeyCode::Char('q') {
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
            KeyCode::Char('4') => Some(View::Worktrees),
            _ => None,
        } {
            let changed = self.view != view;
            self.view = view;
            if changed {
                match view {
                    View::Files => self.files.reload(),
                    View::Status => self.request_selected_diff(),
                    View::History => {
                        self.request_history_diff();
                        self.request_branches();
                    }
                    _ => {}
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
        if self.view == View::Files { return self.handle_files_key(key); }
        if self.view != View::Status {
            return false;
        }
        if let Some(direction) = self.pending_hunk_navigation.take()
            && key.code == KeyCode::Char('c')
        {
            return self.move_to_hunk(direction);
        }

        let handled = match key.code {
            KeyCode::Char('w') => {
                self.focus = match self.focus {
                    Focus::Unstaged => Focus::Staged,
                    Focus::Staged => Focus::Unstaged,
                    Focus::Diff => Focus::Unstaged,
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
            KeyCode::Char('l') if self.focus == Focus::Diff => {
                let old = self.diff_horizontal;
                self.diff_horizontal = self
                    .diff_horizontal
                    .saturating_add(4)
                    .min(self.diff_max_width.min(u16::MAX as usize) as u16);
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
            KeyCode::Char('v') if self.focus == Focus::Diff => { self.visual_anchor = self.visual_anchor.xor(Some(self.diff_selected)); true }
            KeyCode::Char('e') => self.edit_selected_note(),
            KeyCode::Char('E') => self.edit_note_externally(),
            KeyCode::Char('d') => { self.pending_g = false; self.delete_selected_note() }
            KeyCode::Char('u') => { self.review.undo(); true }
            KeyCode::Char('y') => self.copy_review(),
            KeyCode::Enter if self.focus != Focus::Diff => self.stage_selected(),
            KeyCode::Char('r') => self.confirm_revert(),
            KeyCode::Char('c') if self.focus == Focus::Staged => self.prepare_commit(false),
            KeyCode::Char('a') => self.stage_all(),
            KeyCode::Char('f') => self.start_operation(OperationKind::Fetch),
            KeyCode::Char('p') => self.start_operation(OperationKind::Push),
            KeyCode::Char('o') => {
                self.diff_fullscreen = !self.diff_fullscreen;
                true
            }
            KeyCode::Char('O') => {
                if let Some(operation) = &mut self.operation {
                    operation.drawer_open = !operation.drawer_open;
                    true
                } else {
                    false
                }
            }
            KeyCode::Char('[') if self.focus == Focus::Diff => {
                self.pending_hunk_navigation = Some(HunkDirection::Previous);
                true
            }
            KeyCode::Char(']') if self.focus == Focus::Diff => {
                self.pending_hunk_navigation = Some(HunkDirection::Next);
                true
            }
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
            if self.history_focus == HistoryFocus::Diff {
                return self.handle_history_diff_key(key);
            }
            return match key.code {
                KeyCode::Esc => { self.history_detail = false; true }
                KeyCode::Char('r') => self.edit_history_message(),
                KeyCode::Down | KeyCode::Char('j') if self.history_focus == HistoryFocus::Files => self.move_history_file(MoveSelection::Down),
                KeyCode::Up | KeyCode::Char('k') if self.history_focus == HistoryFocus::Files => self.move_history_file(MoveSelection::Up),
                KeyCode::Char('h') if self.history_focus == HistoryFocus::Files => self.history_tree.move_selection(MoveSelection::Left),
                KeyCode::Char('l') if self.history_focus == HistoryFocus::Files => {
                    if self.history_tree.move_selection(MoveSelection::Right) {
                        true
                    } else if self.request_history_diff() {
                        self.history_focus = HistoryFocus::Diff;
                        true
                    } else {
                        false
                    }
                },
                _ => false,
            };
        }
        if key.code == KeyCode::Char('l') && !self.history.is_empty() {
            self.history_detail = true;
            self.history_focus = HistoryFocus::Files;
            if let Some(path) = self.history.get(self.history_selected).and_then(|entry| entry.files.first()).map(|file| file.path.clone()) {
                self.history_tree.select_file(Path::new(&path));
                self.request_history_diff();
            }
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
                self.history_input = Some(HistoryInput { title: "Search history", value: self.history_query.clone(), kind: HistoryInputKind::Search });
                return true;
            }
            KeyCode::Char('n') => return self.move_history_match(1),
            KeyCode::Char('N') => return self.move_history_match(-1),
            KeyCode::Esc if !self.history_query.is_empty() => {
                self.history_query.clear();
                self.history_matches.clear();
                self.history_match = 0;
                return true;
            },
            KeyCode::Char('a') => {
                self.history_actions = Some((vec![HistoryAction::Reword, HistoryAction::Revert, HistoryAction::Undo, HistoryAction::Uncommit, HistoryAction::SoftReset, HistoryAction::MixedReset], 0));
                return true;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.history_selected = self.history_selected.saturating_add(1).min(self.history.len().saturating_sub(1));
            }
            KeyCode::Up | KeyCode::Char('k') => self.history_selected = self.history_selected.saturating_sub(1),
            KeyCode::PageDown => self.history_selected = self.history_selected.saturating_add(10).min(self.history.len().saturating_sub(1)),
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
                self.history.get(self.history_selected).map(|entry| entry.id.clone())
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
            KeyCode::Char('l') => { self.diff_fullscreen = true; true }
            KeyCode::Char('r') => self.edit_history_message(),
            KeyCode::Down | KeyCode::Char('j') => self.move_diff_selection(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_diff_selection(-1),
            KeyCode::PageDown => self.move_diff_selection(10),
            KeyCode::PageUp => self.move_diff_selection(-10),
            KeyCode::Char('n') => self.open_note(false),
            KeyCode::Char('N') => self.open_note(true),
            KeyCode::Char('C') => self.open_file_note(),
            KeyCode::Char('v') => { self.visual_anchor = self.visual_anchor.xor(Some(self.diff_selected)); true }
            KeyCode::Char('e') => self.edit_selected_note(),
            KeyCode::Char('E') => self.edit_note_externally(),
            KeyCode::Char('u') => { self.review.undo(); true }
            KeyCode::Char('y') => self.copy_review(),
            _ => false,
        }
    }

    fn move_diff_selection(&mut self, amount: isize) -> bool {
        let old = self.diff_selected;
        self.diff_selected = self.diff_selected
            .saturating_add_signed(amount)
            .min(self.diff_len().saturating_sub(1));
        old != self.diff_selected
    }

    fn handle_branch_key(&mut self, key: KeyEvent) -> bool {
        let len = self.branches.len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('b') => self.history_branches = false,
            KeyCode::Down | KeyCode::Char('j') => self.branch_selected = self.branch_selected.saturating_add(1).min(len.saturating_sub(1)),
            KeyCode::Up | KeyCode::Char('k') => self.branch_selected = self.branch_selected.saturating_sub(1),
            KeyCode::Char('/') => self.history_input = Some(HistoryInput { title: "Search branches", value: String::new(), kind: HistoryInputKind::BranchSearch }),
            KeyCode::Char('n') => return self.move_branch_match(1),
            KeyCode::Char('N') => return self.move_branch_match(-1),
            KeyCode::Enter => {
                let Some(branch) = self.branches.get(self.branch_selected) else { return false; };
                if branch.is_local {
                    self.send_mutation(Mutation::CheckoutBranch { name: branch.name.clone() });
                } else {
                    let name = branch.name.split_once('/').map_or(branch.name.as_str(), |(_, name)| name).to_owned();
                    self.confirmation = Some(Confirmation {
                        title: "Track remote branch",
                        prompt: format!("Create and check out local branch {name}?"),
                        action: ConfirmAction::Mutation(Mutation::CreateBranch { name, target: branch.id.clone(), checkout: true }),
                    });
                }
            }
            KeyCode::Char('c') => {
                let Some(target) = self.history.get(self.history_selected).map(|entry| entry.id.clone()) else { return false; };
                self.history_input = Some(HistoryInput { title: "Create branch", value: String::new(), kind: HistoryInputKind::CreateBranch { target } });
            }
            KeyCode::Char('r') => {
                let Some(branch) = self.branches.get(self.branch_selected).filter(|branch| branch.is_local) else { return false; };
                self.history_input = Some(HistoryInput { title: "Rename branch", value: branch.name.clone(), kind: HistoryInputKind::RenameBranch { reference: branch.reference.clone() } });
            }
            KeyCode::Char('d') => {
                let Some(branch) = self.branches.get(self.branch_selected).filter(|branch| branch.is_local && !branch.is_head) else { return false; };
                self.confirmation = Some(Confirmation {
                    title: "Delete branch",
                    prompt: format!("Delete {} at {}? Recover with: git branch {} {}", branch.name, &branch.id[..8], branch.name, branch.id),
                    action: ConfirmAction::Mutation(Mutation::DeleteBranch { reference: branch.reference.clone() }),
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
            let input = self.history_input.take().expect("history input checked above");
            let value = input.value.trim().to_owned();
            match input.kind {
                HistoryInputKind::Search => self.update_history_search(value),
                HistoryInputKind::BranchSearch => {
                    self.branch_query = value.clone();
                    self.select_branch_query(&value);
                }
                HistoryInputKind::CreateBranch { target } if !value.is_empty() => {
                    self.confirmation = Some(Confirmation {
                        title: "Create branch",
                        prompt: format!("Create {value} at {} and check it out?", &target[..8]),
                        action: ConfirmAction::CreateBranch { name: value, target },
                    });
                }
                HistoryInputKind::RenameBranch { reference } if !value.is_empty() => self.send_mutation(Mutation::RenameBranch { reference, name: value }),
                _ => {}
            }
            return true;
        }
        let mut changed = false;
        if let Some(input) = &mut self.history_input {
            match key.code {
                KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::CONTROL) => { input.value.push(character); changed = true; }
                KeyCode::Backspace => { input.value.pop(); changed = true; }
                _ => return false,
            }
        }
        if changed {
            let input = self.history_input.as_ref().expect("history input checked above");
            let kind = input.kind.clone();
            let value = input.value.clone();
            match kind {
                HistoryInputKind::Search => self.update_history_search(value),
                HistoryInputKind::BranchSearch => {
                    self.branch_query = value.clone();
                    self.select_branch_query(&value);
                }
                _ => {}
            }
        }
        true
    }

    fn update_history_search(&mut self, query: String) {
        self.history_query = query.clone();
        if query.is_empty() {
            self.history_matches.clear();
            self.history_match = 0;
        } else if self.worker.commands.try_send(Command::HistorySearch { generation: self.generation, query }).is_err() {
            self.message = Some("repository operation queue is full".into());
        }
    }

    fn select_history_match(&mut self) {
        let Some(id) = self.history_matches.get(self.history_match) else { return; };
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
        if self.history_matches.is_empty() { return false; }
        self.history_match = self.history_match.saturating_add_signed(amount).min(self.history_matches.len() - 1);
        self.select_history_match();
        true
    }

    fn select_branch_query(&mut self, query: &str) {
        if query.is_empty() { return; }
        if let Some(index) = self.branches.iter().position(|branch| branch.name.to_lowercase().contains(&query.to_lowercase())) {
            self.branch_selected = index;
        }
    }

    fn move_branch_match(&mut self, amount: isize) -> bool {
        let query = self.branch_query.as_str();
        if query.is_empty() || self.branches.is_empty() { return false; }
        let matches = self.branches.iter().enumerate().filter_map(|(index, branch)| branch.name.to_lowercase().contains(&query.to_lowercase()).then_some(index)).collect::<Vec<_>>();
        let Some(position) = matches.iter().position(|index| *index == self.branch_selected) else { return false; };
        self.branch_selected = matches[position.saturating_add_signed(amount).min(matches.len().saturating_sub(1))];
        true
    }

    fn handle_history_action_key(&mut self, key: KeyEvent) -> bool {
        let Some((actions, selected)) = &mut self.history_actions else { return false; };
        match key.code {
            KeyCode::Esc => { self.history_actions = None; return true; }
            KeyCode::Down | KeyCode::Char('j') => *selected = selected.saturating_add(1).min(actions.len().saturating_sub(1)),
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
        let Some(entry) = self.history.get(self.history_selected).cloned() else { return false; };
        if matches!(action, HistoryAction::Reword) { return self.edit_history_message(); }
        if matches!(action, HistoryAction::Revert) {
            self.confirmation = Some(Confirmation { title: "Revert commit", prompt: format!("Create a commit reverting {} {}?", &entry.id[..8], entry.subject), action: ConfirmAction::PrepareRevert(entry.id.clone()) });
            return true;
        }
        let target = match action {
            HistoryAction::Undo | HistoryAction::Uncommit => self.branches.iter().find(|branch| branch.is_head)
                .and_then(|branch| self.history.iter().find(|entry| entry.id == branch.id))
                .and_then(|entry| entry.parents.first()).cloned(),
            HistoryAction::SoftReset | HistoryAction::MixedReset => Some(entry.id.clone()),
            _ => None,
        };
        let Some(target) = target else {
            self.request_branches();
            self.message = Some("current branch parent is unavailable; refresh and try again".into());
            return true;
        };
        let soft = matches!(action, HistoryAction::Undo | HistoryAction::SoftReset);
        let label = if soft { "Keep changes staged" } else { "Keep changes unstaged" };
        self.confirmation = Some(Confirmation {
            title: "Reset branch",
            prompt: format!("Reset the current branch to {}? {label}; working files are preserved.", &target[..8]),
            action: ConfirmAction::Mutation(Mutation::Reset { target, soft }),
        });
        true
    }

    fn request_branches(&mut self) {
        if self.worker.commands.try_send(Command::Branches { generation: self.generation }).is_err() {
            self.message = Some("repository operation queue is full".into());
        }
    }

    fn edit_history_message(&mut self) -> bool {
        let Some(entry) = self.history.get(self.history_selected) else { return false; };
        if entry.parents.len() > 1 {
            self.message = Some("git history cannot reword merge commits".into());
            return true;
        }
        let Some(command) = self.external_editor.clone() else {
            self.message = Some("no editor configured; set editor, $VISUAL, or $EDITOR".into());
            return true;
        };
        let id = entry.id.clone();
        let message = match crate::terminal::edit_text(&command, &entry.message) {
            Ok(message) => message,
            Err(error) => {
                self.message = Some(format!("external editor failed: {error:#}"));
                return true;
            }
        };
        if message.trim().is_empty() {
            self.message = Some("commit message is empty".into());
            return true;
        }
        if message.trim_end() == entry.message.trim_end() {
            return true;
        }
        self.busy = true;
        if self.worker.commands.try_send(Command::PrepareReword { id, message }).is_err() {
            self.busy = false;
            self.message = Some("repository operation queue is full".into());
        }
        true
    }

    fn move_history_file(&mut self, direction: MoveSelection) -> bool {
        let changed = self.history_tree.move_selection(direction);
        if changed {
            self.request_history_diff();
        }
        changed
    }

    fn request_history_diff(&mut self) -> bool {
        let Some(id) = self.history.get(self.history_selected).map(|entry| entry.id.clone()) else {
            self.history_diff = None;
            self.diff = None;
            self.diff_key = None;
            return false;
        };
        let Some(path) = self.history_tree.selected_file().map(|file| file.full_path_str().to_owned()) else {
            self.history_diff = None;
            self.diff = None;
            self.diff_key = None;
            return false;
        };
        // Keep the current history diff visible until its asynchronous replacement arrives.
        if self.history_diff.is_none() {
            self.diff = None;
            self.diff_key = None;
        }
        if self.worker.commands.try_send(Command::HistoryDiff {
            generation: self.generation,
            id,
            path,
        }).is_ok() {
            true
        } else {
            self.history_diff = None;
            self.diff = None;
            self.diff_key = None;
            false
        }
    }

    fn sync_history_tree(&mut self) {
        let paths = self.history.get(self.history_selected).into_iter()
            .flat_map(|entry| &entry.files)
            .map(|file| Path::new(&file.path))
            .collect::<Vec<_>>();
        if let Err(error) = self.history_tree.update(&paths) {
            self.message = Some(format!("failed to build commit file tree: {error}"));
        }
    }

    fn append_history_page(&mut self, cursor: Option<HistoryCursor>, page: HistoryPage) {
        let previous_selection = self.history_selected;
        if cursor.is_none() {
            self.history.clear();
            self.history_graph.clear();
            self.history_lanes = history_graph::Graph::default();
            self.history_graph_width = 1;
            self.history_selected = 0;
        }
        let rows = self.history_lanes.append(page.entries.iter().map(|entry| history_graph::Commit {
            id: &entry.id,
            parents: &entry.parents,
        }));
        self.history_graph_width = self.history_graph_width.max(rows.iter().map(|row| row.cells.len()).max().unwrap_or(1));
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
                self.history_restore = self.history.get(self.history_selected).map(|entry| entry.id.clone());
            }
            self.history_generation = Some(self.generation);
        }
        if self.history_loading || self.history_exhausted {
            return;
        }
        if self.worker.commands.try_send(Command::History {
            generation: self.generation,
            cursor: self.history_cursor,
        }).is_ok() {
            self.history_loading = true;
        } else {
            self.message = Some("repository operation queue is full".into());
        }
    }

    fn handle_editor_key(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Esc {
            let abort_revert = self.editor.as_ref().is_some_and(|editor| matches!(editor.kind, CommitKind::Revert));
            self.editor = None;
            if abort_revert {
                self.send_mutation(Mutation::AbortRevert);
            }
            return true;
        }
        if self.busy {
            return true;
        }
        if key.code == KeyCode::Char('a') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return self.prepare_commit(true);
        }
        if matches!(key.code, KeyCode::Char('d') | KeyCode::Char('s'))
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
        if key.code == KeyCode::Esc { self.note_editor = None; return true; }
        if (key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL))
            || (key.code == KeyCode::Enter && key.modifiers.is_empty())
        {
            return self.save_note_editor();
        }
        let editor = self.note_editor.as_mut().expect("note editor checked above");
        match key.code {
            KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::CONTROL) => editor.text.push(character),
            KeyCode::Enter => editor.text.push('\n'),
            KeyCode::Backspace => { editor.text.pop(); }
            _ => return false,
        }
        true
    }

    fn save_note_editor(&mut self) -> bool {
        let editor = self.note_editor.take().expect("note editor checked above");
        let result = match editor.id {
            Some(id) => self.review.edit(id, editor.text),
            None => self.review.add(editor.text, editor.target, editor.anchor),
        };
        self.message = result.err().map(|error| error.to_string());
        true
    }

    fn copy_review(&mut self) -> bool {
        let text = match review::markdown(&self.review.draft) {
            Ok(text) => text,
            Err(error) => { self.message = Some(error.to_string()); return true; }
        };
        let result = std::process::Command::new(&self.clipboard).args(["--type", "text/markdown"])
            .stdin(std::process::Stdio::piped()).spawn().and_then(|mut child| {
                use std::io::Write;
                let written = child.stdin.take().expect("piped stdin").write_all(text.as_bytes());
                let status = child.wait();
                written.and(status)
            });
        match result {
            Ok(status) if status.success() => { self.review.mark_exported(); self.message = Some("Review copied".into()); }
            Ok(status) => self.message = Some(format!("clipboard command exited with {status}")),
            Err(error) => self.message = Some(format!("clipboard export failed: {error}")),
        }
        true
    }

    fn handle_confirmation_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('y') | KeyCode::Enter => {
                let confirmation = self
                    .confirmation
                    .take()
                    .expect("confirmation checked above");
                match confirmation.action {
                    ConfirmAction::Mutation(mutation) => self.send_mutation(mutation),
                    ConfirmAction::PrepareRevert(id) => {
                        self.busy = true;
                        if self.worker.commands.try_send(Command::PrepareRevert { id }).is_err() {
                            self.busy = false;
                            self.message = Some("repository operation queue is full".into());
                        }
                    }
                    ConfirmAction::CreateBranch { name, target } => self.send_mutation(Mutation::CreateBranch { name, target, checkout: true }),
                }
                true
            }
            KeyCode::Char('n') => {
                let confirmation = self.confirmation.take().expect("confirmation checked above");
                if let ConfirmAction::CreateBranch { name, target } = confirmation.action {
                    self.send_mutation(Mutation::CreateBranch { name, target, checkout: false });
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
        self.last_fallback_refresh = Instant::now();
        self.diff = None;
        self.diff_key = None;
        self.request_status_refresh();
    }

    fn request_status_refresh(&mut self) -> bool {
        if self.view == View::Files { self.files.reload(); }
        self.generation = self.generation.wrapping_add(1);
        self.history_loading = false;
        if self.worker.commands.try_send(Command::Refresh { generation: self.generation }).is_ok() {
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
        // Keep the current status diff visible until its asynchronous replacement arrives.
        if self.history_diff.take().is_some() {
            self.diff = None;
            self.diff_key = None;
        }
        if self
            .worker
            .commands
            .try_send(Command::Diff {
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

    fn selected_key(&self) -> Option<DiffKey> {
        let staged = match self.focus {
            Focus::Unstaged => false,
            Focus::Staged => true,
            Focus::Diff => self.diff_staged,
        };
        let tree = if staged { &self.staged_tree } else { &self.unstaged_tree };
        Some(DiffKey {
            path: tree.selected_file()?.full_path_str().to_owned(),
            staged,
        })
    }

    fn enter_diff(&mut self, staged: bool) -> bool {
        if self.selected_status(staged).is_none() { return false; }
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
        let tree = if staged { &self.staged_tree } else { &self.unstaged_tree };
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
                self.diff_selected = self.diff_selected
                    .saturating_add_signed(amount)
                    .min(self.diff_len().saturating_sub(1));
                old != self.diff_selected
            }
        };
        if changed && self.focus != Focus::Diff { self.request_selected_diff(); }
        changed
    }

    fn move_to_hunk(&mut self, direction: HunkDirection) -> bool {
        let Some(diff) = &self.diff else { return false; };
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
        let Some(target) = target else { return false; };
        self.diff_selected = target;
        true
    }

    fn move_to_start(&mut self) {
        match self.focus {
            Focus::Unstaged => { self.unstaged_tree.move_selection(MoveSelection::Top); }
            Focus::Staged => { self.staged_tree.move_selection(MoveSelection::Top); }
            Focus::Diff => self.diff_selected = 0,
        }
        if self.focus != Focus::Diff {
            self.request_selected_diff();
        }
    }

    fn move_to_end(&mut self) -> bool {
        match self.focus {
            Focus::Unstaged => { self.unstaged_tree.move_selection(MoveSelection::End); }
            Focus::Staged => { self.staged_tree.move_selection(MoveSelection::End); }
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
                    self.unstaged_tree.selected_item().map(|item| Mutation::StageDirectory {
                        path: item.info().full_path_str().to_owned(),
                    })
                },
                |item| Some(Mutation::StageFile {
                    path: item.path.clone(),
                    status: item.status,
                }),
            ),
            Focus::Staged => self.selected_status(true).map_or_else(
                || {
                    self.staged_tree.selected_item().map(|item| Mutation::UnstageDirectory {
                        path: item.info().full_path_str().to_owned(),
                    })
                },
                |item| Some(Mutation::UnstageFile {
                    path: item.path.clone(),
                }),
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
            Focus::Unstaged if !self.unstaged.is_empty() => Some(Mutation::StageDirectory {
                path: "*".into(),
            }),
            Focus::Staged if !self.staged.is_empty() => Some(Mutation::UnstageDirectory {
                path: "*".into(),
            }),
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
            Focus::Unstaged => self.selected_status(false).map(|item| Mutation::RevertFile {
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
        let Some(key) = self.diff_key.clone() else { return false; };
        self.note_editor = Some(NoteEditor { id: None, target: Target::File { path: key.path }, anchor: None, text: String::new() });
        true
    }

    fn open_note(&mut self, hunk: bool) -> bool {
        if self.view == View::Files { return !hunk && self.open_source_note(false); }
        let Some(key) = self.diff_key.clone() else { return false; };
        if hunk {
            let Some((_, index)) = self.selected_line_with_hunk() else { return false; };
            let hash = self.diff.as_ref().expect("selected diff exists").hunks[index].header_hash;
            self.note_editor = Some(NoteEditor { id: None, target: Target::Hunk { path: key.path, header: hash }, anchor: None, text: String::new() });
            return true;
        }
        let Some((line, hunk_index)) = self.selected_line_with_hunk() else { return false; };
        let side = if line.line_type == DiffLineType::Delete { Side::Old } else { Side::New };
        let Some(number) = (if side == Side::Old { line.position.old_lineno } else { line.position.new_lineno }) else { return false; };
        let excerpt = line.content.to_string();
        let (start, end) = if let Some(anchor) = self.visual_anchor.take() {
            let mut expected = None;
            let mut range_start = None;
            let mut range_end = None;
            for index in anchor.min(self.diff_selected)..=anchor.max(self.diff_selected) {
                let Some((candidate, candidate_hunk)) = self.line_at(index) else { return false; };
                let candidate_side = if candidate.line_type == DiffLineType::Delete { Side::Old } else { Side::New };
                let candidate_number = if candidate_side == Side::Old { candidate.position.old_lineno } else { candidate.position.new_lineno };
                let Some(candidate_number) = candidate_number else { self.message = Some("Range must contain numbered lines".into()); return false; };
                if candidate_hunk != hunk_index || candidate_side != side || expected.is_some_and(|wanted| wanted != candidate_number) {
                    self.message = Some("Range must be contiguous lines on one side in one hunk".into());
                    return false;
                }
                expected = Some(candidate_number + 1);
                range_start.get_or_insert(candidate_number);
                range_end = Some(candidate_number);
            }
            (
                range_start.expect("range starts above"),
                range_end.expect("range ends above"),
            )
        } else { (number, number) };
        let (context_before, context_after) = self.anchor_context(self.diff_selected);
        let anchor = Anchor { path: key.path.clone(), side, start, end, excerpt, excerpt_offset: number.saturating_sub(start), context_before, context_after, snapshot: self.generation, stale: false };
        self.note_editor = Some(NoteEditor { id: None, target: Target::Lines { path: key.path, side, start, end }, anchor: Some(anchor), text: String::new() });
        true
    }

    fn anchor_context(&self, index: usize) -> (Option<String>, Option<String>) {
        let lines = self.diff.as_ref().into_iter().flat_map(|diff| &diff.hunks).flat_map(|hunk| &hunk.lines).collect::<Vec<_>>();
        let context = |line: Option<&&asyncgit::DiffLine>| line
            .filter(|line| line.line_type != DiffLineType::Header)
            .map(|line| line.content.to_string());
        (context(index.checked_sub(1).and_then(|index| lines.get(index))), context(lines.get(index + 1)))
    }

    fn selected_line_with_hunk(&self) -> Option<(&asyncgit::DiffLine, usize)> { self.line_at(self.diff_selected) }
    fn line_at(&self, index: usize) -> Option<(&asyncgit::DiffLine, usize)> {
        let mut current = 0;
        for (hunk, h) in self.diff.as_ref()?.hunks.iter().enumerate() { for line in &h.lines { if current == index { return Some((line, hunk)); } current += 1; } }
        None
    }
    fn selected_note(&self) -> Option<u64> {
        if self.view == View::Files { return self.selected_source_note(); }
        let key = self.diff_key.as_ref()?;
        self.review.draft.notes.iter().find(|note| match &note.target {
            Target::Source { .. } => false,
            Target::File { path } => path == &key.path,
            Target::Hunk { path, header } => path == &key.path && self.selected_line_with_hunk().is_some_and(|(_, index)| self.diff.as_ref().is_some_and(|diff| diff.hunks[index].header_hash == *header)),
            Target::Lines { path, start, end, .. } => path == &key.path && matches!(self.selected_line_with_hunk(), Some((line, _)) if line.position.old_lineno.is_some_and(|n| n >= *start && n <= *end) || line.position.new_lineno.is_some_and(|n| n >= *start && n <= *end)),
        }).map(|note| note.id)
    }
    fn edit_selected_note(&mut self) -> bool {
        let Some(id) = self.selected_note() else { return false; };
        let note = self.review.draft.notes.iter().find(|note| note.id == id).expect("selected note exists");
        self.note_editor = Some(NoteEditor { id: Some(id), target: note.target.clone(), anchor: note.anchor.clone(), text: note.text.clone() });
        true
    }
    fn edit_note_externally(&mut self) -> bool {
        let Some(command) = self.external_editor.clone() else {
            self.message = Some("no editor configured; set editor, $VISUAL, or $EDITOR".into());
            return true;
        };
        if !self.edit_selected_note() && !self.open_note(false) {
            return false;
        }
        let editor = self.note_editor.as_mut().expect("note editor opened above");
        match crate::terminal::edit_text(&command, &editor.text) {
            Ok(text) => editor.text = text,
            Err(error) => self.message = Some(format!("external editor failed: {error:#}")),
        }
        true
    }

    fn delete_selected_note(&mut self) -> bool { let Some(id) = self.selected_note() else { return false; }; self.review.delete(id); true }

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
        if self.busy || self.staged.is_empty() && !amend {
            return false;
        }
        self.busy = true;
        self.operation = Some(OperationState {
            kind: OperationKind::Commit,
            started: Instant::now(),
            output: Vec::new(),
            drawer_open: false,
            scroll: 0,
            active: true,
            ansi_escape: false,
        });
        if self
            .worker
            .commands
            .try_send(Command::PrepareCommit { amend })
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
        self.busy = true;
        self.message = None;
        if matches!(&mutation, Mutation::Commit { .. }) {
            if let Some(operation) = &mut self.operation {
                operation.kind = OperationKind::Commit;
                operation.started = Instant::now();
                operation.active = true;
            } else {
                self.operation = Some(OperationState {
                    kind: OperationKind::Commit,
                    started: Instant::now(),
                    output: Vec::new(),
                    drawer_open: false,
                    scroll: 0,
                    active: true,
                    ansi_escape: false,
                });
            }
        }
        if self
            .worker
            .commands
            .try_send(Command::Mutate(mutation))
            .is_err()
        {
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
            started: Instant::now(),
            output: Vec::new(),
            drawer_open: false,
            scroll: 0,
            active: true,
            ansi_escape: false,
        });
        if self
            .worker
            .commands
            .try_send(Command::Operate(kind))
            .is_err()
        {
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
                b'\n' | b'\t' => operation.output.push(byte),
                0x20..=0x7e | 0x80..=0xff => operation.output.push(byte),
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
                .iter()
                .filter(|&&byte| byte == b'\n')
                .count()
                .saturating_sub(1),
        )
        .unwrap_or(u16::MAX);
    }

    pub fn tick(&mut self) -> bool {
        let operation_active = self.operation.as_ref().is_some_and(|operation| operation.active);
        let fallback_due = self.last_fallback_refresh.elapsed() >= FALLBACK_REFRESH_INTERVAL;
        if fallback_due {
            self.last_fallback_refresh = Instant::now();
            self.schedule_external_refresh(RefreshScope::History);
        }
        operation_active || fallback_due
    }

    fn diff_len(&self) -> usize {
        self.diff.as_ref().map_or(0, |diff| diff.lines)
    }

    pub fn draw(&self, frame: &mut Frame) {
        let [tabs, body, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        frame.render_widget(Paragraph::new(self.tabs()), tabs);
        match self.view {
            View::Status => self.draw_status(frame, body),
            View::History => self.draw_history(frame, body),
            View::Files => self.draw_source_view(frame, body),
            _ => frame.render_widget(Paragraph::new(format!("{} view", self.view.title())), body),
        }
        self.draw_footer(frame, footer);
        self.draw_operation_drawer(frame);
        if let Some(editor) = &self.editor {
            self.draw_editor(frame, editor);
        }
        if let Some(input) = &self.history_input {
            let area = centered_size(frame.area(), 64, 3);
            frame.render_widget(Clear, area);
            frame.render_widget(Paragraph::new(input.value.as_str()).block(Block::default().title(input.title).borders(Borders::ALL)), area);
        }
        if let Some((actions, selected)) = &self.history_actions {
            let area = centered_size(frame.area(), 36, actions.len() as u16 + 2);
            let lines = actions.iter().enumerate().map(|(index, action)| {
                let label = match action {
                    HistoryAction::Reword => "Reword",
                    HistoryAction::Revert => "Revert",
                    HistoryAction::Undo => "Undo last commit",
                    HistoryAction::Uncommit => "Uncommit and unstage",
                    HistoryAction::SoftReset => "Soft reset to selection",
                    HistoryAction::MixedReset => "Mixed reset to selection",
                };
                Line::styled(label, if index == *selected { Style::default().bg(Color::DarkGray).fg(Color::White) } else { Style::default() })
            }).collect::<Vec<_>>();
            frame.render_widget(Clear, area);
            frame.render_widget(Paragraph::new(lines).block(Block::default().title("Commit action").borders(Borders::ALL)), area);
        }
        if let Some(confirmation) = &self.confirmation {
            self.draw_confirmation(frame, confirmation);
        } else if self.discard_confirmation {
            self.draw_confirmation_prompt(frame, "Discard review", "Discard unexported feedback?");
        }
    }

    fn tabs(&self) -> Line<'static> {
        Line::from(
            View::ALL
                .into_iter()
                .map(|view| {
                    let style = if view == self.view {
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::DarkGray)
                    };
                    Span::styled(format!(" {} {} ", view.number(), view.title()), style)
                })
                .collect::<Vec<_>>(),
        )
    }

    fn draw_history(&self, frame: &mut Frame, area: Rect) {
        if self.history_branches {
            self.draw_branches(frame, area);
            return;
        }
        if self.history_detail && self.diff_fullscreen {
            self.draw_diff(frame, area);
            return;
        }
        if self.history_detail {
            let [sidebar, diff] = Layout::horizontal([
                Constraint::Percentage(40),
                Constraint::Percentage(60),
            ]).areas(area);
            self.draw_commit_sidebar(frame, sidebar);
            if self.history_diff.is_some() {
                self.draw_diff(frame, diff);
            } else {
                frame.render_widget(Paragraph::new("Select a file and press l to open its diff").block(Block::default().title("Diff").borders(Borders::ALL)), diff);
            }
            return;
        }
        let [list_area, sidebar] = Layout::horizontal([
            Constraint::Percentage(60),
            Constraint::Percentage(40),
        ]).areas(area);
        let height = list_area.height.saturating_sub(2) as usize;
        let start = viewport_start(self.history_selected, self.history.len(), height);
        let lines = self.history.iter().enumerate().skip(start).take(height).map(|(index, entry)| {
            let decorations = if entry.decorations.is_empty() { String::new() } else { format!(" ({})", entry.decorations.join(", ")) };
            let short_id = &entry.id[..entry.id.len().min(8)];
            let mut spans = self.history_graph.get(index).map_or_else(
                || vec![Span::styled(format!("●{:width$} ", "", width = self.history_graph_width.saturating_sub(1)), Style::default().fg(Color::White))],
                |row| history_graph_spans(row, self.history_graph_width),
            );
            spans.extend([
                Span::styled(short_id, Style::default().fg(Color::Magenta)),
                Span::styled(format!(" {} ", format_commit_date(entry.time, entry.time_offset_minutes)), Style::default().fg(Color::Blue)),
                Span::styled(&entry.author, Style::default().fg(Color::Green)),
                Span::styled(
                    format!("{decorations} "),
                    Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                ),
                Span::styled(&entry.subject, Style::default().fg(Color::White)),
            ]);
            let style = if index == self.history_selected { Style::default().bg(Color::DarkGray).fg(Color::White) } else { Style::default() };
            Line::from(spans).style(style)
        }).collect::<Vec<_>>();
        let title = if self.history_loading {
            "Commits loading".to_owned()
        } else if self.history_query.is_empty() {
            "Commits".to_owned()
        } else {
            format!("Commits search {}/{}", self.history_match.saturating_add(1).min(self.history_matches.len()), self.history_matches.len())
        };
        frame.render_widget(Paragraph::new(lines).block(Block::default().title(title).borders(Borders::ALL)), list_area);
        self.draw_commit_sidebar(frame, sidebar);
    }

    fn draw_branches(&self, frame: &mut Frame, area: Rect) {
        let [list, detail] = Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)]).areas(area);
        let height = list.height.saturating_sub(2) as usize;
        let start = viewport_start(self.branch_selected, self.branches.len(), height);
        let lines = self.branches.iter().enumerate().skip(start).take(height).map(|(index, branch)| {
            let kind = if branch.is_local { "local " } else { "remote" };
            let head = if branch.is_head { '*' } else { ' ' };
            let upstream = branch.upstream.as_ref().map(|value| format!(" → {value}")).unwrap_or_default();
            let style = if index == self.branch_selected { Style::default().bg(Color::DarkGray).fg(Color::White) } else { Style::default().fg(if branch.is_local { Color::White } else { Color::Blue }) };
            Line::styled(format!("{head} {kind:6} {}{upstream}", branch.name), style)
        }).collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines).block(Block::default().title("Branches").borders(Borders::ALL)), list);
        let text = self.branches.get(self.branch_selected).map_or_else(
            || Text::from("No branches"),
            |branch| Text::from(vec![
                Line::from(branch.name.clone()),
                Line::from(format!("{}  {}", &branch.id[..8], branch.subject)),
                Line::from(branch.upstream.as_ref().map(|upstream| format!("Upstream: {upstream}")).unwrap_or_else(|| "No upstream".into())),
                Line::from(""),
                Line::from("Enter checkout  c create  r rename  d delete"),
            ]),
        );
        frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }).block(Block::default().title("Branch tip").borders(Borders::ALL)), detail);
    }

    fn draw_commit_sidebar(&self, frame: &mut Frame, area: Rect) {
        let [info, message, files] = Layout::vertical([
            Constraint::Length(6),
            Constraint::Percentage(28),
            Constraint::Min(5),
        ]).areas(area);
        let Some(entry) = self.history.get(self.history_selected) else {
            frame.render_widget(
                Paragraph::new("No commits").block(
                    Block::default()
                        .title(Span::styled("Info", Style::default().fg(Color::DarkGray)))
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::DarkGray)),
                ),
                area,
            );
            return;
        };
        let title_style = Style::default().fg(Color::DarkGray);
        let block = |title, focused| Block::default()
            .title(Span::styled(title, title_style))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(if focused { Color::White } else { Color::DarkGray }));
        let info_text = vec![
            Line::from(vec![
                Span::styled("Author: ", title_style),
                Span::styled(format!("{} <{}>", entry.author, entry.email), Style::default().fg(Color::White)),
            ]),
            Line::from(vec![
                Span::styled("Date:   ", title_style),
                Span::styled(format_commit_date(entry.time, entry.time_offset_minutes), Style::default().fg(Color::White)),
            ]),
            Line::from(vec![
                Span::styled("Sha:    ", title_style),
                Span::styled(&entry.id, Style::default().fg(Color::White)),
            ]),
        ];
        frame.render_widget(Paragraph::new(info_text).block(block("Info".to_owned(), false)), info);
        frame.render_widget(
            Paragraph::new(entry.message.as_str())
                .wrap(Wrap { trim: false })
                .block(block("Message".to_owned(), false)),
            message,
        );
        let height = files.height.saturating_sub(2) as usize;
        let lines = self.history_tree.iterate(0, height).map(|(item, selected)| {
            let path = item.info().full_path_str();
            let status = entry.files.iter().find(|file| file.path == path).map(|file| file.status);
            let indent = "  ".repeat(item.info().indent() as usize);
            let text = match status {
                Some(status) => format!("{status} {indent}{}", item.info().path_str()),
                None => format!(
                    "  {indent}{}{}",
                    if item.kind().is_path_collapsed() { '▸' } else { '▾' },
                    item.info().path_str(),
                ),
            };
            let style = if self.history_detail && self.history_focus == HistoryFocus::Files && selected { Style::default().fg(Color::White).bg(Color::DarkGray) } else { Style::default().fg(if status.is_some() { Color::Yellow } else { Color::White }) };
            Line::styled(text, style)
        }).collect::<Vec<_>>();
        frame.render_widget(
            Paragraph::new(lines).block(block(
                format!("Files: {}", entry.files.len()),
                self.history_detail && self.history_focus == HistoryFocus::Files,
            )),
            files,
        );
    }

    fn draw_status(&self, frame: &mut Frame, area: Rect) {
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
        tree.window_height.set(Some(height));
        let visual = tree.visual_selection().copied().unwrap_or(filetreelist::VisualSelection { count: 0, index: 0 });
        let start = viewport_start(visual.index, visual.count, height);
        let lines = tree.iterate(start, height).map(|(entry, selected)| {
            let info = entry.info();
            let indent = "  ".repeat(info.indent() as usize);
            let active = self.focus == focus && selected;
            let status = (!entry.kind().is_path()).then(|| {
                items
                    .iter()
                    .find(|item| item.path == info.full_path_str())
                    .map(|item| item.status)
                    .unwrap_or(StatusItemType::Modified)
            });
            let style = if active {
                Style::default().bg(Color::DarkGray).fg(Color::White)
            } else {
                Style::default().fg(status.map_or(Color::White, status_color))
            };
            let mut text = status.map_or_else(
                || format!("  {indent}{}{}", if entry.kind().is_path_collapsed() { '▸' } else { '▾' }, info.path_str()),
                |status| format!("{} {indent}{}", status_marker(status), info.path_str()),
            );
            if active && text.len() < width { text.push_str(&" ".repeat(width - text.len())); }
            Line::styled(text, style)
        });
        let border = if self.focus == focus {
            Color::White
        } else {
            Color::DarkGray
        };
        frame.render_widget(
            Paragraph::new(lines.collect::<Vec<_>>()).block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(border)),
            ),
            area,
        );
    }

    fn draw_diff(&self, frame: &mut Frame, area: Rect) {
        let height = area.height.saturating_sub(2) as usize;
        let start = if self.note_editor.is_some() { self.diff_selected.saturating_sub(height / 3) }
            else { viewport_start(self.diff_selected, self.diff_len(), height) };
        let mut flat_index = 0;
        let mut syntax_index = 0;
        let mut lines = Vec::with_capacity(height);
        if let Some(diff) = &self.diff {
            if let Some(key) = &self.diff_key {
                for note in self.review.draft.notes.iter().filter(|note| matches!(&note.target, Target::File { path } if path == &key.path)) {
                    if lines.len() < height {
                        lines.extend(note_lines(note, area.width.saturating_sub(2) as usize));
                    }
                }
                if self.note_editor.as_ref().is_some_and(|editor| matches!(&editor.target, Target::File { path } if path == &key.path)) && lines.len() < height {
                    lines.extend(note_editor_lines(self.note_editor.as_ref().expect("editor checked above"), area.width.saturating_sub(2) as usize));
                }
            }
            'outer: for hunk in &diff.hunks {
                for line in &hunk.lines {
                    if flat_index >= start && lines.len() < height {
                        lines.push(diff_line(
                            line,
                            self.syntax
                                .get(syntax_index)
                                .map(Vec::as_slice)
                                .unwrap_or_default(),
                            self.emphasis
                                .get(syntax_index)
                                .map(Vec::as_slice)
                                .unwrap_or_default(),
                            area.width.saturating_sub(2) as usize,
                            self.diff_horizontal as usize,
                            (self.focus == Focus::Diff
                                || self.view == View::History && self.history_focus == HistoryFocus::Diff)
                                && (flat_index == self.diff_selected
                                    || self.visual_anchor.is_some_and(|anchor| {
                                        flat_index >= anchor.min(self.diff_selected)
                                            && flat_index <= anchor.max(self.diff_selected)
                                    })),
                        ));
                    }
                    if flat_index >= start && lines.len() < height {
                        if let Some(key) = &self.diff_key {
                            if line.line_type == DiffLineType::Header || flat_index == start {
                                for note in &self.review.draft.notes {
                                    if lines.len() >= height { break; }
                                    if matches!(&note.target, Target::Hunk { path, header } if path == &key.path && *header == hunk.header_hash) {
                                        lines.extend(note_lines(note, area.width.saturating_sub(2) as usize));
                                    }
                                }
                            }
                            if flat_index == self.diff_selected && let Some(editor) = &self.note_editor
                                && matches!(editor.target, Target::Hunk { .. }) {
                                lines.extend(note_editor_lines(editor, area.width.saturating_sub(2) as usize));
                            }
                            let side = if line.line_type == DiffLineType::Delete { Side::Old } else { Side::New };
                            let number = if side == Side::Old { line.position.old_lineno } else { line.position.new_lineno };
                            for note in self.review.draft.notes.iter().filter(|note| matches!(&note.target, Target::Lines { path, side: note_side, end, .. } if path == &key.path && *note_side == side && Some(*end) == number)) {
                                if lines.len() >= height { break; }
                                lines.extend(note_lines(note, area.width.saturating_sub(2) as usize));
                            }
                            if self.note_editor.as_ref().is_some_and(|editor| matches!(&editor.target, Target::Lines { path, side: note_side, end, .. } if path == &key.path && *note_side == side && Some(*end) == number)) && lines.len() < height {
                                lines.extend(note_editor_lines(self.note_editor.as_ref().expect("editor checked above"), area.width.saturating_sub(2) as usize));
                            }
                        }
                    }
                    flat_index += 1;
                    syntax_index += 1;
                    if lines.len() >= height {
                        break 'outer;
                    }
                }
            }
        }
        let diff_path = if self.view == View::History {
            self.history_diff.as_ref().map(|(_, path)| path.as_str())
        } else {
            self.diff_key.as_ref().map(|key| key.path.as_str())
        };
        let title = diff_path.map_or("Diff".into(), |path| {
            if self.diff_horizontal == 0 {
                format!("Diff  {path}")
            } else {
                format!("Diff  {path}  x:{}", self.diff_horizontal)
            }
        });
        let border = if self.view == View::History && self.history_focus == HistoryFocus::Diff {
            Color::White
        } else if self.focus == Focus::Diff {
            Color::White
        } else {
            Color::DarkGray
        };
        frame.render_widget(
            Paragraph::new(lines)
                .block(
                    Block::default()
                        .title(title)
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(border)),
                ),
            area,
        );
    }

    fn draw_footer(&self, frame: &mut Frame, area: Rect) {
        frame.render_widget(
            Paragraph::new(self.message.clone().unwrap_or_else(|| self.root.display().to_string())).style(Style::default().fg(Color::DarkGray)),
            area,
        );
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
                            "{} output  [/] scroll  o close",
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
            Text::from(Line::styled("type commit message...", Style::default().fg(Color::DarkGray)))
        } else {
            Text::from(editor.message.as_str())
        };
        frame.render_widget(
            Paragraph::new(message)
                .wrap(Wrap { trim: false })
                .block(
                    Block::default()
                        .title(Span::styled(title, Style::default().add_modifier(Modifier::BOLD)))
                        .borders(Borders::ALL),
                ),
            area,
        );
        let first_line_chars = editor.message.lines().next().map_or(0, |line| line.chars().count());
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
        let height = (line_count.clamp(1, 6) as u16 + 2).min(available_height);
        let scroll = u16::try_from(line_count.saturating_sub(height.saturating_sub(2) as usize)).unwrap_or(u16::MAX);
        let area = Rect::new(editor_area.x, editor_area.bottom(), editor_area.width, height);
        let indicator = if operation.active {
            const SPINNER: [char; 8] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧'];
            SPINNER[(operation.started.elapsed().as_millis() / 80) as usize % SPINNER.len()]
        } else {
            '×'
        };
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(output.as_ref())
                .scroll((scroll, 0))
                .block(Block::default().title(format!("Commit output  {indicator}")).borders(Borders::ALL)),
            area,
        );
    }

    fn draw_confirmation(&self, frame: &mut Frame, confirmation: &Confirmation) {
        self.draw_confirmation_prompt(frame, confirmation.title, &confirmation.prompt);
    }

    fn draw_confirmation_prompt(&self, frame: &mut Frame, title: &str, prompt: &str) {
        let area = centered_size(frame.area(), 56, 7);
        let block = Block::default()
            .title(Span::styled(format!(" {title} "), Style::default().fg(Color::Cyan)))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan))
            .style(Style::default().bg(Color::Rgb(30, 30, 30)));
        let inner = block.inner(area);
        let [message, buttons] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(2),
        ]).areas(inner);
        let [yes, no] = Layout::horizontal([
            Constraint::Length(10),
            Constraint::Length(10),
        ])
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
            ])).alignment(Alignment::Center),
            yes,
        );
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("[ ", button_style),
                Span::styled("n", shortcut_style),
                Span::styled("o ]", button_style),
            ])).alignment(Alignment::Center),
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

fn history_graph_spans(row: &HistoryGraphRow, width: usize) -> Vec<Span<'static>> {
    let mut spans = row.cells.iter().enumerate().map(|(index, cell)| {
        let lane = if *cell == '─' { row.lane } else { index / 2 };
        Span::styled(cell.to_string(), Style::default().fg(history_lane_color(lane)))
    }).collect::<Vec<_>>();
    spans.push(Span::raw(" ".repeat(width.saturating_sub(row.cells.len()) + 1)));
    spans
}

fn history_lane_color(lane: usize) -> Color {
    const COLORS: [Color; 6] = [
        Color::Cyan,
        Color::Yellow,
        Color::Green,
        Color::Magenta,
        Color::Blue,
        Color::Red,
    ];
    COLORS[lane % COLORS.len()]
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
        Target::Lines { start, end, .. } | Target::Source { range: Some((start, end)), .. } => {
            if start == end { format!("Line {start}") } else { format!("Lines {start}–{end}") }
        }
    }
}

fn comment_lines(text: &str, width: usize) -> Vec<Line<'static>> {
    let style = Style::default().fg(Color::White).bg(Color::Rgb(48, 48, 48)).add_modifier(Modifier::BOLD);
    let mut rows = Vec::new();
    for line in text.split('\n') {
        let mut row = String::from("  │ ");
        let mut used = 0;
        for ch in line.chars().map(|ch| if ch.is_control() { ' ' } else { ch }) {
            let columns = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + columns > width.saturating_sub(4).max(1) {
                rows.push(Line::styled(row, style));
                row = String::from("  │ ");
                used = 0;
            }
            row.push(ch);
            used += columns;
        }
        rows.push(Line::styled(row, style));
    }
    rows
}

fn note_editor_lines(editor: &NoteEditor, width: usize) -> Vec<Line<'static>> {
    let mut lines = comment_lines(&format!("{} · editing", note_scope(&editor.target)), width);
    lines.extend(comment_lines(&format!("{}▏", editor.text), width));
    lines.extend(comment_lines("Enter save · Esc cancel", width));
    lines
}

fn note_lines(note: &crate::review::Note, width: usize) -> Vec<Line<'static>> {
    let stale = if note.stale || note.anchor.as_ref().is_some_and(|anchor| anchor.stale) { " · stale" } else { "" };
    let mut lines = comment_lines(&format!("{}{stale}", note_scope(&note.target)), width);
    lines.extend(comment_lines(&note.text, width));
    lines
}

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
            while index < hunk.lines.len() && hunk.lines[index].line_type == DiffLineType::Delete { index += 1; }
            let delete_end = index;
            let add_start = index;
            while index < hunk.lines.len() && hunk.lines[index].line_type == DiffLineType::Add { index += 1; }
            for pair in 0..(delete_end - delete_start).min(index - add_start) {
                let delete = delete_start + pair;
                let add = add_start + pair;
                let (deleted, added) = changed_word_ranges(&hunk.lines[delete].content, &hunk.lines[add].content);
                result[offset + delete] = deleted;
                result[offset + add] = added;
            }
        }
    }
    result
}

fn changed_word_ranges(old: &str, new: &str) -> (Vec<(usize, usize)>, Vec<(usize, usize)>) {
    let diff = TextDiff::configure().diff_words(old, new);
    let (mut deleted, mut added, mut old_at, mut new_at, mut unchanged) = (Vec::new(), Vec::new(), 0, 0, 0);
    for change in diff.iter_all_changes() {
        let len = change.value().len();
        match change.tag() {
            ChangeTag::Equal => {
                if change.value().chars().any(|character| !character.is_whitespace()) { unchanged += change.value().trim().len(); }
                old_at += len;
                new_at += len;
            }
            ChangeTag::Delete => { deleted.push((old_at, old_at + len)); old_at += len; }
            ChangeTag::Insert => { added.push((new_at, new_at + len)); new_at += len; }
        }
    }
    let total = old.trim().len().max(new.trim().len());
    if total == 0 || unchanged as f64 / (total as f64) < 0.2 { (Vec::new(), Vec::new()) } else { (deleted, added) }
}

fn hunk_header_line(content: &str, width: usize, selected: bool) -> Line<'_> {
    let base = Style::default().bg(DIFF_HUNK_BG);
    let mut spans = vec![Span::styled("           ", base)];
    for token in content.split_inclusive(' ') {
        let style = if token.starts_with('-') {
            base.fg(Color::Rgb(220, 130, 130))
        } else if token.starts_with('+') {
            base.fg(Color::Rgb(140, 210, 160))
        } else if token.starts_with("@@") {
            base.fg(if selected { Color::Yellow } else { Color::Rgb(100, 170, 230) })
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
    let background = match line.line_type {
        DiffLineType::Add => DIFF_ADD_BG,
        DiffLineType::Delete => DIFF_DELETE_BG,
        DiffLineType::Header => DIFF_HUNK_BG,
        DiffLineType::None => Color::Reset,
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
        gutter_style = gutter_style.add_modifier(Modifier::BOLD);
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
        if start == end { continue; }
        let mut style = syntax
            .iter()
            .find(|span| span.start <= start && end <= span.end)
            .map_or_else(|| Style::default().bg(background), |span| syntax_style(span.style, background));
        if emphasis.iter().any(|&(from, to)| from <= start && end <= to) {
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
    let used = visible.iter().map(|span| UnicodeWidthStr::width(span.content.as_ref())).sum::<usize>();
    spans.append(&mut visible);
    if used < code_width {
        spans.push(Span::styled(" ".repeat(code_width - used), Style::default().bg(background)));
    }
    Line::from(spans)
}

fn clip_spans<'a>(spans: Vec<Span<'a>>, mut skip: usize, width: usize) -> Vec<Span<'a>> {
    let mut remaining = width;
    let mut result = Vec::new();
    for span in spans {
        if remaining == 0 { break; }
        let mut text = String::new();
        for character in span.content.chars() {
            let columns = UnicodeWidthChar::width(character).unwrap_or(0);
            if skip >= columns {
                skip -= columns;
                continue;
            }
            if skip > 0 {
                skip = 0;
                if remaining > 0 { text.push(' '); remaining -= 1; }
                continue;
            }
            if columns > remaining { break; }
            text.push(character);
            remaining -= columns;
        }
        if !text.is_empty() { result.push(Span::styled(text, span.style)); }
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
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += if month <= 2 { 1 } else { 0 };
    format!("{year:04}-{month:02}-{day:02}")
}

impl Drop for App {
    fn drop(&mut self) {
        self.watcher.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history_app(count: usize) -> (tempfile::TempDir, App) {
        let temp = tempfile::tempdir().expect("temporary repository");
        let repository = git2::Repository::init(temp.path()).expect("repository");
        let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("empty tree");
        let tree = repository.find_tree(tree_id).expect("tree");
        let mut parent = None;
        for index in 0..count {
            let signature = git2::Signature::new("Test", "test@example.com", &git2::Time::new(index as i64, 0)).expect("signature");
            let parents = parent.iter().collect::<Vec<_>>();
            let id = repository.commit(None, &signature, &signature, &format!("commit {index}"), &tree, &parents).expect("commit");
            parent = Some(repository.find_commit(id).expect("parent"));
        }
        if let Some(parent) = parent {
            repository.reference("refs/heads/main", parent.id(), true, "fixture").expect("branch");
            repository.set_head("refs/heads/main").expect("head");
        }
        let mut app = App::new(temp.path().to_path_buf(), View::Status, 30, None, None);
        app.request_history();
        (temp, app)
    }

    fn complete_history_page(app: &mut App) {
        loop {
            let completion = app.worker.completions.recv_timeout(Duration::from_secs(10)).expect("history completion");
            if matches!(completion, Completion::History { .. }) {
                assert!(matches!(&completion, Completion::History { page: Ok(_), .. }));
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
                page: Ok(crate::repository::HistoryPage { entries: Vec::new(), next: None }),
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
            page: Ok(crate::repository::HistoryPage { entries: Vec::new(), next: None }),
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
        let target = walk.last().expect("root commit").expect("commit id").to_string();
        app.history_query = "commit 0".into();
        app.history_matches = vec![target.clone()];
        app.select_history_match();
        assert!(app.history_loading);
        complete_history_page(&mut app);
        assert_eq!(app.history[app.history_selected].id, target);
        assert!(!app.history_loading);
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
        let mut app = App::new(root, View::Status, 30, None, None);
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
        let mut app = App::new(temp.path().to_path_buf(), View::Status, 30, None, None);
        app.generation = 5;
        app.unstaged = vec![status("alpha"), status("beta")];
        let paths = app.unstaged.iter().map(|item| Path::new(&item.path)).collect::<Vec<_>>();
        app.unstaged_tree.update(&paths).expect("build initial tree");
        app.unstaged_tree.select_file(Path::new("beta"));

        app.complete(Completion::Status {
            generation: 4,
            unstaged: vec![status("stale")],
            staged: Vec::new(),
            renames: Vec::new(),
        });
        assert_eq!(app.unstaged_tree.selected_file().expect("selected file").full_path_str(), "beta");

        app.complete(Completion::Status {
            generation: 5,
            unstaged: vec![status("gamma"), status("beta")],
            staged: Vec::new(),
            renames: Vec::new(),
        });
        assert_eq!(app.unstaged_tree.selected_file().expect("selected file").full_path_str(), "beta");
    }

    #[test]
    fn operation_output_is_sanitized_and_bounded() {
        let temp = tempfile::tempdir().expect("temporary repository");
        git2::Repository::init(temp.path()).expect("initialize repository");
        let mut app = App::new(temp.path().to_path_buf(), View::Status, 30, None, None);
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

    fn status(path: &str) -> StatusItem {
        StatusItem {
            path: path.into(),
            status: StatusItemType::Modified,
        }
    }
}
