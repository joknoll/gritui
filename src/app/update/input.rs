use crate::app::{App, Effect, View, history::PageLoad, status::Focus};
use crate::repository::OperationKind;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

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
            match key.code {
                KeyCode::Char('y') | KeyCode::Enter => self.quit = true,
                KeyCode::Char('n') | KeyCode::Esc => self.diff.discard_confirmation = false,
                _ => return false,
            }
            return true;
        }
        if key.code == KeyCode::Char('?') {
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
        if key.code == KeyCode::Char('r') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.review.redo();
            return true;
        }
        if key.code == KeyCode::Char('O') {
            return self.operations.current.as_mut().is_some_and(|operation| {
                operation.drawer_open = !operation.drawer_open;
                true
            });
        }
        if matches!(key.code, KeyCode::Char('[' | ']'))
            && let Some(operation) = &mut self.operations.current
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
                self.status.focus = match self.status.focus {
                    Focus::Unstaged => Focus::Staged,
                    Focus::Staged | Focus::Diff => Focus::Unstaged,
                };
                self.request_selected_diff();
                true
            }
            KeyCode::Char('h') if self.status.focus != Focus::Diff => self.move_tree_left(),
            KeyCode::Char('l') if self.status.focus != Focus::Diff => {
                if self.move_tree_right() {
                    true
                } else {
                    self.enter_diff(self.status.focus == Focus::Staged)
                }
            }
            KeyCode::Char('h') if self.status.focus == Focus::Diff => {
                let old = self.diff.horizontal;
                self.diff.horizontal = self.diff.horizontal.saturating_sub(4);
                old != self.diff.horizontal
            }
            KeyCode::Char('l') if self.status.focus == Focus::Diff && !self.diff.fullscreen => {
                self.diff.fullscreen = true;
                true
            }
            KeyCode::Char('l') if self.status.focus == Focus::Diff => {
                let old = self.diff.horizontal;
                self.diff.horizontal = self
                    .diff
                    .horizontal
                    .saturating_add(4)
                    .min(u16::try_from(self.diff.max_width).unwrap_or(u16::MAX));
                old != self.diff.horizontal
            }
            KeyCode::Tab => match self.status.focus {
                Focus::Staged => self.enter_diff(true),
                Focus::Unstaged => {
                    self.status.focus = Focus::Staged;
                    self.request_selected_diff();
                    true
                }
                Focus::Diff => {
                    self.status.focus = Focus::Unstaged;
                    self.request_selected_diff();
                    true
                }
            },
            KeyCode::BackTab => match self.status.focus {
                Focus::Unstaged => self.enter_diff(false),
                Focus::Staged => {
                    self.status.focus = Focus::Unstaged;
                    self.request_selected_diff();
                    true
                }
                Focus::Diff => {
                    self.status.focus = Focus::Staged;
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
                if self.chrome.pending_g {
                    self.move_to_start();
                    self.chrome.pending_g = false;
                } else {
                    self.chrome.pending_g = true;
                }
                true
            }
            KeyCode::Char('n') => self.open_note(false),
            KeyCode::Char('N') => self.open_note(true),
            KeyCode::Char('C') => self.open_file_note(),
            KeyCode::Char('v') if self.status.focus == Focus::Diff => {
                self.diff.visual_anchor = self.diff.visual_anchor.xor(Some(self.diff.selected));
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
            KeyCode::Char('c')
                if self.operations.revert != crate::repository::RevertStatus::None =>
            {
                self.prepare_commit(false)
            }
            KeyCode::Char('A') => match self.operations.revert {
                crate::repository::RevertStatus::Owned(operation) => self
                    .request_revert(crate::repository::RevertCommand::PreviewAbort { operation }),
                crate::repository::RevertStatus::Unmanaged => {
                    self.chrome.message = Some(crate::repository::UNMANAGED_REVERT.into());
                    true
                }
                crate::repository::RevertStatus::None => false,
            },
            KeyCode::Char('c') if self.status.focus == Focus::Staged => self.prepare_commit(false),
            KeyCode::Char('a') => self.stage_all(),
            KeyCode::Char('f') => self.start_operation(OperationKind::Fetch),
            KeyCode::Char('p') => self.start_operation(OperationKind::Push),
            KeyCode::Char('o') => self.open_selected_file(),
            KeyCode::Char('[') => self.operations.current.as_mut().is_some_and(|operation| {
                operation.scroll = operation.scroll.saturating_sub(1);
                true
            }),
            KeyCode::Char(']') => self.operations.current.as_mut().is_some_and(|operation| {
                operation.scroll = operation.scroll.saturating_add(1);
                true
            }),
            KeyCode::Esc if self.status.focus == Focus::Diff => {
                self.diff.fullscreen = false;
                self.status.focus = if self.diff.staged {
                    Focus::Staged
                } else {
                    Focus::Unstaged
                };
                true
            }
            KeyCode::Char('R') => {
                self.reload();
                true
            }
            KeyCode::Char('<') => {
                self.settings.status_pane_percent =
                    self.settings.status_pane_percent.saturating_sub(2).max(20);
                true
            }
            KeyCode::Char('>') => {
                self.settings.status_pane_percent = (self.settings.status_pane_percent + 2).min(45);
                true
            }
            _ => false,
        };
        if key.code != KeyCode::Char('g') {
            self.chrome.pending_g = false;
        }
        handled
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
