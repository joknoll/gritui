use crossterm::event::KeyEvent;

use crate::{
    app::{
        App, Effect, View,
        diff::HunkDirection,
        history::PageLoad,
        keymap::{self, ConfirmKey, GlobalKey, Nav, ReviewKey, StatusKey},
        status::Focus,
    },
    config::clamp_status_pane,
    repository::{OperationKind, RevertCommand, RevertStatus, UNMANAGED_REVERT},
};

/// Rows moved by PageUp/PageDown in the Status lists and diff.
const PAGE_ROWS: isize = 10;
/// Columns the diff scrolls sideways per `h`/`l`.
pub(in crate::app) const DIFF_SCROLL_COLUMNS: u16 = 4;
/// Percentage points `<`/`>` move the Status pane divider.
const PANE_STEP: u16 = 2;

impl App {
    pub(in crate::app) fn handle_key(&mut self, key: KeyEvent) -> bool {
        if self.operations.confirmation.is_some() {
            return self.handle_confirmation_key(key);
        }
        if self.notes.chooser.is_some() {
            return self.handle_note_chooser_key(key);
        }
        if self.history.input.is_some() {
            return self.handle_history_input_key(key);
        }
        if self.history.actions.is_some() {
            return self.handle_history_action_key(key);
        }
        if self.notes.editor.is_some() {
            return self.handle_note_editor_key(key);
        }
        if self.operations.commit_editor.is_some()
            && !self.operations.commit_editor_hidden
            && !self.chrome.help_open
        {
            return self.handle_editor_key(key);
        }
        if self.chrome.help_open {
            return self.handle_help_key(key);
        }
        if self.diff.discard_confirmation {
            match keymap::confirm(key) {
                Some(ConfirmKey::Accept) => self.quit = true,
                Some(ConfirmKey::Decline | ConfirmKey::Dismiss) => {
                    self.diff.discard_confirmation = false;
                }
                None => return false,
            }
            return true;
        }
        let global = keymap::global(key);
        if matches!(global, Some(GlobalKey::Help)) {
            self.notes.preview_prefix = None;
            self.notes.pending_navigation = None;
            self.chrome.help_open = true;
            self.chrome.help_scroll = 0;
            return true;
        }
        if let Some(handled) = self.handle_preview_shortcut(key) {
            return handled;
        }
        if let Some(handled) = self.handle_note_shortcut(key) {
            return handled;
        }
        match global {
            Some(GlobalKey::Redo) => {
                self.review.redo();
                return true;
            }
            Some(GlobalKey::ToggleOutput) => {
                return self.operations.current.as_mut().is_some_and(|operation| {
                    operation.drawer_open = !operation.drawer_open;
                    true
                });
            }
            Some(GlobalKey::ScrollOutput(direction))
                if self
                    .operations
                    .current
                    .as_ref()
                    .is_some_and(|operation| operation.drawer_open) =>
            {
                return self.scroll_output(direction);
            }
            Some(GlobalKey::Quit) => return self.request_quit(),
            Some(GlobalKey::ShowView(view)) => return self.show_view(view),
            Some(GlobalKey::Help | GlobalKey::ScrollOutput(_)) | None => {}
        }
        match self.view {
            View::History => self.handle_history_key(key),
            View::Files => self.handle_files_key(key),
            View::Status => self.handle_status_key(key),
        }
    }

    fn scroll_output(&mut self, direction: HunkDirection) -> bool {
        self.operations.current.as_mut().is_some_and(|operation| {
            operation.scroll = match direction {
                HunkDirection::Previous => operation.scroll.saturating_sub(1),
                HunkDirection::Next => operation.scroll.saturating_add(1),
            };
            true
        })
    }

    fn request_quit(&mut self) -> bool {
        if self
            .operations
            .current
            .as_ref()
            .is_some_and(|operation| operation.active)
        {
            self.chrome.message = Some("Operation still running · O show output".into());
            return true;
        }
        if self.review.dirty() {
            self.diff.discard_confirmation = true;
            self.chrome.message =
                Some("Discard review draft? y/Enter confirm  n/Esc cancel".into());
            return true;
        }
        self.quit = true;
        false
    }

    fn show_view(&mut self, view: View) -> bool {
        let changed = self.view != view;
        self.view = view;
        if changed {
            self.diff.fullscreen = false;
            self.diff.visual_anchor = None;
            self.files.visual = None;
            self.chrome.pending_g = false;
            self.files.pending_g = false;
            self.notes.active = None;
            self.notes.pending_delete = false;
            self.notes.pending_navigation = None;
            self.notes.preview_prefix = None;
            match view {
                View::Files => self.reload_files(),
                View::Status => self.request_selected_diff(),
                View::History => {
                    self.request_history_diff();
                    self.request_branches();
                }
            }
        }
        if view == View::History
            && (self.history.generation != Some(self.refresh.generation)
                || (self.history.entries.is_empty() && self.history.page != PageLoad::Loading))
        {
            self.request_history();
        }
        changed
    }

    fn handle_status_key(&mut self, key: KeyEvent) -> bool {
        let action = keymap::status(key);
        let handled = action.is_some_and(|action| self.apply_status_key(action));
        if !matches!(action, Some(StatusKey::Move(Nav::GPrefix))) {
            self.chrome.pending_g = false;
        }
        handled
    }

    fn apply_status_key(&mut self, action: StatusKey) -> bool {
        let diff_focus = self.status.focus == Focus::Diff;
        match action {
            StatusKey::SwitchList => {
                self.status.focus = match self.status.focus {
                    Focus::Unstaged => Focus::Staged,
                    Focus::Staged | Focus::Diff => Focus::Unstaged,
                };
                self.request_selected_diff();
                true
            }
            StatusKey::Move(Nav::Left) if !diff_focus => self.move_tree_left(),
            StatusKey::Move(Nav::Right) if !diff_focus => {
                self.move_tree_right() || self.enter_diff(self.status.focus == Focus::Staged)
            }
            StatusKey::Move(Nav::Left) => {
                let old = self.diff.horizontal;
                self.diff.horizontal = self.diff.horizontal.saturating_sub(DIFF_SCROLL_COLUMNS);
                old != self.diff.horizontal
            }
            StatusKey::Move(Nav::Right) if !self.diff.fullscreen => {
                self.diff.fullscreen = true;
                true
            }
            StatusKey::Move(Nav::Right) => {
                let old = self.diff.horizontal;
                self.diff.horizontal = self
                    .diff
                    .horizontal
                    .saturating_add(DIFF_SCROLL_COLUMNS)
                    .min(u16::try_from(self.diff.max_width).unwrap_or(u16::MAX));
                old != self.diff.horizontal
            }
            StatusKey::NextPane => match self.status.focus {
                Focus::Staged => self.enter_diff(true),
                Focus::Unstaged => self.focus_list(Focus::Staged),
                Focus::Diff => self.focus_list(Focus::Unstaged),
            },
            StatusKey::PreviousPane => match self.status.focus {
                Focus::Unstaged => self.enter_diff(false),
                Focus::Staged => self.focus_list(Focus::Unstaged),
                Focus::Diff => self.focus_list(Focus::Staged),
            },
            StatusKey::Move(Nav::Down) => self.move_selection(1),
            StatusKey::Move(Nav::Up) => self.move_selection(-1),
            StatusKey::Move(Nav::PageDown) => self.move_selection(PAGE_ROWS),
            StatusKey::Move(Nav::PageUp) => self.move_selection(-PAGE_ROWS),
            StatusKey::Move(Nav::Bottom) => self.move_to_end(),
            StatusKey::Move(Nav::GPrefix) => {
                if self.chrome.pending_g {
                    self.move_to_start();
                    self.chrome.pending_g = false;
                } else {
                    self.chrome.pending_g = true;
                }
                true
            }
            StatusKey::Review(ReviewKey::ToggleVisual) if !diff_focus => false,
            StatusKey::Review(review) => self.apply_review_key(review),
            StatusKey::Stage => self.stage_selected(),
            StatusKey::Revert => self.confirm_revert(),
            StatusKey::Commit
                if self.operations.revert != RevertStatus::None
                    || self.status.focus == Focus::Staged =>
            {
                self.prepare_commit(false)
            }
            StatusKey::AbortRevert => match self.operations.revert {
                RevertStatus::Owned(operation) => {
                    self.request_revert(RevertCommand::PreviewAbort { operation })
                }
                RevertStatus::Unmanaged => {
                    self.chrome.message = Some(UNMANAGED_REVERT.into());
                    true
                }
                RevertStatus::None => false,
            },
            StatusKey::StageAll => self.stage_all(),
            StatusKey::Fetch => self.start_operation(OperationKind::Fetch),
            StatusKey::Push => self.start_operation(OperationKind::Push),
            StatusKey::OpenFile => self.open_selected_file(),
            StatusKey::ScrollOutput(direction) => self.scroll_output(direction),
            StatusKey::Back if diff_focus => {
                self.diff.fullscreen = false;
                self.status.focus = if self.diff.staged {
                    Focus::Staged
                } else {
                    Focus::Unstaged
                };
                true
            }
            StatusKey::Move(Nav::Top) | StatusKey::Commit | StatusKey::Back => false,
            StatusKey::Reload => {
                self.reload();
                true
            }
            StatusKey::ShrinkPane => {
                self.settings.status_pane_percent =
                    clamp_status_pane(self.settings.status_pane_percent.saturating_sub(PANE_STEP));
                true
            }
            StatusKey::GrowPane => {
                self.settings.status_pane_percent =
                    clamp_status_pane(self.settings.status_pane_percent.saturating_add(PANE_STEP));
                true
            }
        }
    }

    fn focus_list(&mut self, focus: Focus) -> bool {
        self.status.focus = focus;
        self.request_selected_diff();
        true
    }

    /// Note commands shared by the Status diff, the History diff and file history.
    pub(in crate::app) fn apply_review_key(&mut self, key: ReviewKey) -> bool {
        match key {
            ReviewKey::NoteLines => self.open_note(false),
            ReviewKey::NoteHunk => self.open_note(true),
            ReviewKey::NoteFile => self.open_file_note(),
            ReviewKey::ToggleVisual => {
                self.diff.visual_anchor = self.diff.visual_anchor.xor(Some(self.diff.selected));
                true
            }
            ReviewKey::EditNote => self.edit_selected_note(),
            ReviewKey::EditNoteExternally => self.edit_note_externally(),
            ReviewKey::Undo => {
                self.review.undo();
                true
            }
            ReviewKey::CopyReview => self.copy_review(),
        }
    }

    pub(in crate::app) fn open_selected_file(&mut self) -> bool {
        let key = if self.view == View::History {
            self.diff.key.clone()
        } else {
            self.selected_key()
        };
        let Some(key) = key else {
            return false;
        };
        let worktree_path = if self.view == View::History {
            self.history
                .diff
                .as_ref()
                .map_or(key.path.as_str(), |(_, path)| path.as_str())
        } else {
            &key.path
        };
        let (path, relative) = crate::path_label::worktree_file(&self.settings.root, worktree_path);
        let line = if self.view == View::History || self.status.focus == Focus::Diff {
            self.selected_line_with_hunk()
                .and_then(|(line, _)| line.position.new_lineno)
        } else {
            None
        };
        let Some(command) = self.settings.editor.clone() else {
            self.chrome.message =
                Some("no editor configured; set editor, $VISUAL, or $EDITOR".into());
            return true;
        };
        self.context.effects.push(Effect::EditWorktree {
            command,
            path,
            relative,
            line,
        });
        true
    }
}
