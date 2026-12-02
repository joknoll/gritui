use crate::app::{App, View, history::HistoryFocus};
use crate::path_tree::Expansion;
use crate::path_tree::MoveSelection;
use crate::repository::Command;
use crossterm::event::{KeyCode, KeyEvent};
use grit_lib::repo_relpath::storage_string;

impl App {
    pub(in crate::app::history) fn handle_history_detail_key(&mut self, key: KeyEvent) -> bool {
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            self.history.focus = match (self.history.focus, key.code == KeyCode::BackTab) {
                (HistoryFocus::Files, false) | (HistoryFocus::Commit, true) => HistoryFocus::Diff,
                (HistoryFocus::Diff, false) | (HistoryFocus::Files, true) => HistoryFocus::Commit,
                _ => HistoryFocus::Files,
            };
            self.diff.fullscreen = false;
            self.chrome.pending_g = false;
            if self.history.focus == HistoryFocus::Diff {
                self.request_history_diff();
            }
            return true;
        }
        if self.history.focus == HistoryFocus::Diff {
            return self.handle_history_diff_key(key);
        }
        if key.code == KeyCode::Esc {
            if self.history.focus == HistoryFocus::Commit {
                self.history.focus = HistoryFocus::Files;
            } else {
                self.history.detail = false;
            }
            self.chrome.pending_g = false;
            return true;
        }
        if key.code == KeyCode::Char('r') {
            return self.edit_history_message();
        }
        let pending_g = std::mem::take(&mut self.chrome.pending_g);
        if self.history.focus == HistoryFocus::Commit {
            let (height, max_scroll) = self.context.metrics.history_commit_viewport;
            let old = self.history.commit_scroll;
            let page = height.saturating_sub(1).max(1);
            self.history.commit_scroll = match key.code {
                KeyCode::Down | KeyCode::Char('j') => old.saturating_add(1),
                KeyCode::Up | KeyCode::Char('k') => old.saturating_sub(1),
                KeyCode::PageDown => old.saturating_add(page),
                KeyCode::PageUp => old.saturating_sub(page),
                KeyCode::Home => 0,
                KeyCode::End | KeyCode::Char('G') => max_scroll,
                KeyCode::Char('g') if pending_g => 0,
                KeyCode::Char('g') => {
                    self.chrome.pending_g = true;
                    return true;
                }
                _ => return false,
            }
            .min(max_scroll);
            return self.history.commit_scroll != old;
        }
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.move_history_file(MoveSelection::Down),
            KeyCode::Up | KeyCode::Char('k') => self.move_history_file(MoveSelection::Up),
            KeyCode::PageDown => self.move_history_file(MoveSelection::PageDown(
                self.context.metrics.history_tree_height.unwrap_or(0),
            )),
            KeyCode::PageUp => self.move_history_file(MoveSelection::PageUp(
                self.context.metrics.history_tree_height.unwrap_or(0),
            )),
            KeyCode::Home => self.move_history_file(MoveSelection::Top),
            KeyCode::End | KeyCode::Char('G') => self.move_history_file(MoveSelection::End),
            KeyCode::Char('g') if pending_g => self.move_history_file(MoveSelection::Top),
            KeyCode::Char('g') => {
                self.chrome.pending_g = true;
                true
            }
            KeyCode::Left | KeyCode::Char('h') => self.move_history_file(MoveSelection::Left),
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Enter => {
                if self.history.tree.selected_file().is_some() {
                    self.request_history_diff();
                    self.history.focus = HistoryFocus::Diff;
                    true
                } else {
                    self.move_history_file(MoveSelection::Right)
                }
            }
            _ => false,
        }
    }

    pub(in crate::app) fn handle_history_diff_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc => {
                if self.diff.fullscreen {
                    self.diff.fullscreen = false;
                } else {
                    self.history.focus = HistoryFocus::Files;
                }
                true
            }
            KeyCode::Char('l') => {
                self.diff.fullscreen = true;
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
            _ => false,
        }
    }

    pub(in crate::app) fn request_history_diff(&mut self) -> bool {
        let Some(id) = self
            .history
            .entries
            .get(self.history.selected)
            .map(|entry| entry.id.clone())
        else {
            self.clear_history_diff();
            return false;
        };
        let Some(path) = self
            .history
            .tree
            .selected_file()
            .map(|(path, _)| storage_string(path))
        else {
            self.clear_history_diff();
            return false;
        };
        if self.history.diff.as_ref() == Some(&(id.clone(), path.clone()))
            && self.diff.file.is_some()
        {
            return true;
        }
        let request = (self.refresh.generation, id.clone(), path.clone());
        if self.history.diff_request.as_ref() == Some(&request) {
            return true;
        }
        self.clear_history_diff();
        if self
            .queue_repository(Command::HistoryDiff {
                generation: self.refresh.generation,
                id,
                path,
            })
            .is_ok()
        {
            self.history.diff_request = Some(request);
            true
        } else {
            self.chrome.message = Some("repository operation queue is full".into());
            false
        }
    }

    pub(in crate::app::history) fn sync_history_tree(&mut self) {
        let id = self
            .history
            .entries
            .get(self.history.selected)
            .map(|entry| entry.id.clone());
        let changed = self.history.detail_id != id;
        if changed {
            self.history.detail_id = id;
            self.history.commit_scroll = 0;
            if self.history.diff.is_some() || self.history.diff_request.is_some() {
                self.clear_history_diff();
            }
        }
        let paths = self
            .history
            .entries
            .get(self.history.selected)
            .into_iter()
            .flat_map(|entry| &entry.files)
            .map(|file| (file.path.clone(), file.status));
        self.history.tree.replace(paths, Expansion::Expanded);
        if changed {
            self.ensure_history_file_selected();
        }
        if self.history.detail && self.view == View::History {
            self.request_history_diff();
        }
    }

    fn move_history_file(&mut self, direction: MoveSelection) -> bool {
        let changed = self.history.tree.move_selection(direction);
        if changed {
            self.request_history_diff();
        }
        changed
    }

    fn ensure_history_file_selected(&mut self) {
        if self.history.tree.selected_file().is_none()
            && let Some(path) = self
                .history
                .entries
                .get(self.history.selected)
                .and_then(|entry| entry.files.first())
        {
            self.history.tree.select_file(&path.path);
        }
    }

    fn clear_history_diff(&mut self) {
        if self.view == View::History || self.history.diff.is_some() {
            self.diff.file = None;
            self.diff.key = None;
            self.diff.syntax.clear();
            self.diff.emphasis.clear();
            self.diff.selected = 0;
            self.diff.horizontal = 0;
            self.diff.visual_anchor = None;
            self.notes.active = None;
            self.notes.pending_delete = false;
        }
        self.history.diff = None;
        self.history.diff_request = None;
    }
}
