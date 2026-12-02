use crate::app::{App, Effect, View, history::PageLoad, status::Focus};
use crate::repository::OperationKind;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

impl App {
    pub(in crate::app) fn handle_key(&mut self, key: KeyEvent) -> bool {
        if self.confirmation.is_some() {
            return self.handle_confirmation_key(key);
        }
        if self.note_chooser.is_some() {
            return self.handle_note_chooser_key(key);
        }
        if self.history.input.is_some() {
            return self.handle_history_input_key(key);
        }
        if self.history.actions.is_some() {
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
                }
            }
            if view == View::History
                && (self.history.generation != Some(self.generation)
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
                let old = self.diff_horizontal;
                self.diff_horizontal = self.diff_horizontal.saturating_sub(4);
                old != self.diff_horizontal
            }
            KeyCode::Char('l') if self.status.focus == Focus::Diff && !self.diff_fullscreen => {
                self.diff_fullscreen = true;
                true
            }
            KeyCode::Char('l') if self.status.focus == Focus::Diff => {
                let old = self.diff_horizontal;
                self.diff_horizontal = self
                    .diff_horizontal
                    .saturating_add(4)
                    .min(u16::try_from(self.diff_max_width).unwrap_or(u16::MAX));
                old != self.diff_horizontal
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
            KeyCode::Char('v') if self.status.focus == Focus::Diff => {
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
            KeyCode::Char('c') if self.grit_revert != crate::repository::RevertStatus::None => {
                self.prepare_commit(false)
            }
            KeyCode::Char('A') => match self.grit_revert {
                crate::repository::RevertStatus::Owned(operation) => self
                    .request_revert(crate::repository::RevertCommand::PreviewAbort { operation }),
                crate::repository::RevertStatus::Unmanaged => {
                    self.message = Some(crate::repository::UNMANAGED_REVERT.into());
                    true
                }
                crate::repository::RevertStatus::None => false,
            },
            KeyCode::Char('c') if self.status.focus == Focus::Staged => self.prepare_commit(false),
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
            KeyCode::Esc if self.status.focus == Focus::Diff => {
                self.diff_fullscreen = false;
                self.status.focus = if self.diff_staged {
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

    pub(in crate::app) fn open_selected_file(&mut self) -> bool {
        let key = if self.view == View::History {
            self.diff_key.clone()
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
        let (path, relative) = crate::path_label::worktree_file(&self.root, worktree_path);
        let line = if self.view == View::History || self.status.focus == Focus::Diff {
            self.selected_line_with_hunk()
                .and_then(|(line, _)| line.position.new_lineno)
        } else {
            None
        };
        let Some(command) = self.external_editor.clone() else {
            self.message = Some("no editor configured; set editor, $VISUAL, or $EDITOR".into());
            return true;
        };
        self.effects.push(Effect::EditWorktree {
            command,
            path,
            relative,
            line,
        });
        true
    }
}
