use super::DiffRequest;
use crate::app::keymap;
use crate::app::keymap::DetailKey;
use crate::app::keymap::HistoryDiffKey;
use crate::app::keymap::Nav;
use crate::app::{
    App, Effect, SyntaxTarget, View,
    diff::{self, DiffPreview, DiffTarget, LoadedDiff},
    history::HistoryFocus,
    update::EditTarget,
};
use crate::paths::{Expansion, MoveSelection};
use crate::report::error_summary;
use crate::repository::Command;
use crate::repository::DiffOrigin;
use crate::repository::{FileDiff, RepositoryResult};
use crossterm::event::KeyEvent;

use crate::repository::path::{storage_bytes, storage_string};

/// Diff rows moved by PageUp/PageDown in the History diff.
const PAGE_ROWS: isize = 10;

impl App {
    pub(in crate::app::history) fn handle_history_detail_key(&mut self, key: KeyEvent) -> bool {
        let action = keymap::history_detail(key);
        if let Some(DetailKey::NextPane | DetailKey::PreviousPane) = action {
            let backwards = matches!(action, Some(DetailKey::PreviousPane));
            self.history.detail.focus = match (self.history.detail.focus, backwards) {
                (HistoryFocus::Files, false) | (HistoryFocus::Commit, true) => HistoryFocus::Diff,
                (HistoryFocus::Diff, false) | (HistoryFocus::Files, true) => HistoryFocus::Commit,
                _ => HistoryFocus::Files,
            };
            self.diff.fullscreen = false;
            self.chrome.pending_g = false;
            if self.history.detail.focus == HistoryFocus::Diff {
                self.request_history_diff();
            }
            return true;
        }
        if self.history.detail.focus == HistoryFocus::Diff {
            return self.handle_history_diff_key(key);
        }
        match action {
            Some(DetailKey::Back) => {
                if self.history.detail.focus == HistoryFocus::Commit {
                    self.history.detail.focus = HistoryFocus::Files;
                } else {
                    self.history.detail.open = false;
                }
                self.chrome.pending_g = false;
                return true;
            }
            Some(DetailKey::Reword) => return self.edit_history_message(),
            _ => {}
        }
        let pending_g = std::mem::take(&mut self.chrome.pending_g);
        if self.history.detail.focus == HistoryFocus::Commit {
            return self.scroll_commit_message(action, pending_g);
        }
        let tree_height = self.context.metrics.history_tree_height.unwrap_or(0);
        let movement = match action {
            Some(DetailKey::Move(Nav::Down)) => MoveSelection::Down,
            Some(DetailKey::Move(Nav::Up)) => MoveSelection::Up,
            Some(DetailKey::Move(Nav::PageDown)) => MoveSelection::PageDown(tree_height),
            Some(DetailKey::Move(Nav::PageUp)) => MoveSelection::PageUp(tree_height),
            Some(DetailKey::Move(Nav::Top)) => MoveSelection::Top,
            Some(DetailKey::Move(Nav::Bottom)) => MoveSelection::End,
            Some(DetailKey::Move(Nav::GPrefix)) if pending_g => MoveSelection::Top,
            Some(DetailKey::Move(Nav::GPrefix)) => {
                self.chrome.pending_g = true;
                return true;
            }
            Some(DetailKey::Move(Nav::Left)) => MoveSelection::Left,
            Some(DetailKey::Move(Nav::Right) | DetailKey::Open)
                if self.history.detail.tree.selected_file().is_some() =>
            {
                self.request_history_diff();
                self.history.detail.focus = HistoryFocus::Diff;
                return true;
            }
            Some(DetailKey::Move(Nav::Right) | DetailKey::Open) => MoveSelection::Right,
            Some(
                DetailKey::NextPane | DetailKey::PreviousPane | DetailKey::Back | DetailKey::Reword,
            )
            | None => return false,
        };
        self.move_history_file(movement)
    }

    fn scroll_commit_message(&mut self, action: Option<DetailKey>, pending_g: bool) -> bool {
        let (height, max_scroll) = self.context.metrics.history_commit_viewport;
        let old = self.history.detail.commit_scroll;
        let page = height.saturating_sub(1).max(1);
        self.history.detail.commit_scroll = match action {
            Some(DetailKey::Move(Nav::Down)) => old.saturating_add(1),
            Some(DetailKey::Move(Nav::Up)) => old.saturating_sub(1),
            Some(DetailKey::Move(Nav::PageDown)) => old.saturating_add(page),
            Some(DetailKey::Move(Nav::PageUp)) => old.saturating_sub(page),
            Some(DetailKey::Move(Nav::Top)) => 0,
            Some(DetailKey::Move(Nav::Bottom)) => max_scroll,
            Some(DetailKey::Move(Nav::GPrefix)) if pending_g => 0,
            Some(DetailKey::Move(Nav::GPrefix)) => {
                self.chrome.pending_g = true;
                return true;
            }
            _ => return false,
        }
        .min(max_scroll);
        self.history.detail.commit_scroll != old
    }

    pub(in crate::app) fn handle_history_diff_key(&mut self, key: KeyEvent) -> bool {
        match keymap::history_diff(key) {
            Some(HistoryDiffKey::Back) => {
                if self.diff.fullscreen {
                    self.diff.fullscreen = false;
                } else {
                    self.history.detail.focus = HistoryFocus::Files;
                }
                true
            }
            Some(HistoryDiffKey::Fullscreen) => {
                self.diff.fullscreen = true;
                true
            }
            Some(HistoryDiffKey::OpenFile) => self.open_selected_file(),
            Some(HistoryDiffKey::Reword) => self.edit_history_message(),
            Some(HistoryDiffKey::Move(Nav::Down)) => self.move_diff_selection(1),
            Some(HistoryDiffKey::Move(Nav::Up)) => self.move_diff_selection(-1),
            Some(HistoryDiffKey::Move(Nav::PageDown)) => self.move_diff_selection(PAGE_ROWS),
            Some(HistoryDiffKey::Move(Nav::PageUp)) => self.move_diff_selection(-PAGE_ROWS),
            Some(HistoryDiffKey::Review(review)) => self.apply_review_key(review),
            Some(HistoryDiffKey::Move(_)) | None => false,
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
            .detail
            .tree
            .selected_file()
            .map(|(path, _)| storage_string(path))
        else {
            self.clear_history_diff();
            return false;
        };
        if let Some(diff) = self.diff.loaded()
            && diff.commit() == Some((&id, &path))
        {
            // The highlight is dropped when another view's job replaces it or its reply
            // arrives elsewhere, so a shown diff without one asks again; repeats hit the cache.
            if diff.syntax.is_empty()
                && let Some(revision) = diff.commit_revision()
            {
                let target = SyntaxTarget::History {
                    generation: self.refresh.generation,
                    revision,
                    id,
                    path: path.clone(),
                };
                let job = diff::syntax_job(target, &path, &diff.file);
                self.context.effects.push(Effect::Highlight(job));
            }
            return true;
        }
        let generation = self.refresh.generation;
        if self
            .history
            .detail
            .diff_request
            .as_ref()
            .is_some_and(|request| {
                request.generation == generation && request.id == id && request.path == path
            })
        {
            return true;
        }
        self.clear_history_diff();
        let revision = self.history.detail.diff_revision.wrapping_add(1);
        if self
            .queue_repository(Command::CommitFileDiff {
                origin: DiffOrigin::History,
                revision,
                id: id.clone(),
                path: path.clone(),
            })
            .is_err()
        {
            return false;
        }
        self.history.detail.diff_revision = revision;
        self.history.detail.diff_request = Some(DiffRequest {
            revision,
            generation,
            id,
            path,
        });
        true
    }

    /// Applies the reply to the outstanding `request_history_diff` if its selection is still shown.
    pub(in crate::app) fn complete_history_diff(
        &mut self,
        revision: u64,
        id: String,
        path: String,
        result: RepositoryResult<FileDiff>,
    ) -> bool {
        if self
            .history
            .detail
            .diff_request
            .take_if(|request| {
                request.revision == revision
                    && request.generation == self.refresh.generation
                    && request.id == id
                    && request.path == path
            })
            .is_none()
        {
            return false;
        }
        let selected = self.view == View::History
            && self
                .history
                .entries
                .get(self.history.selected)
                .is_some_and(|entry| entry.id == id)
            && self
                .history
                .detail
                .tree
                .selected_file()
                .is_some_and(|(file, _)| file == storage_bytes(&path).as_ref());
        if !selected {
            return false;
        }
        match result {
            Ok(diff) => {
                let target = SyntaxTarget::History {
                    generation: self.refresh.generation,
                    revision,
                    id: id.clone(),
                    path: path.clone(),
                };
                let job = diff::syntax_job(target, &path, &diff);
                self.context.effects.push(Effect::Highlight(job));
                self.diff.open(DiffPreview::loaded(
                    DiffTarget::Commit { revision, id, path },
                    diff,
                ));
            }
            Err(error) => {
                self.diff.open(DiffPreview::Empty);
                self.chrome.message = Some(error_summary(&error));
            }
        }
        true
    }

    pub(in crate::app::history) fn sync_history_tree(&mut self) {
        let id = self
            .history
            .entries
            .get(self.history.selected)
            .map(|entry| entry.id.clone());
        let changed = self.history.detail.id != id;
        if changed {
            self.history.detail.id = id;
            self.history.detail.commit_scroll = 0;
            if self.diff.loaded().and_then(LoadedDiff::commit).is_some()
                || self.history.detail.diff_request.is_some()
            {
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
        self.history.detail.tree.replace(paths, Expansion::Expanded);
        if changed {
            self.ensure_history_file_selected();
        }
        if self.history.detail.open && self.view == View::History {
            self.request_history_diff();
        }
    }

    fn move_history_file(&mut self, direction: MoveSelection) -> bool {
        let changed = self.history.detail.tree.move_selection(direction);
        if changed {
            self.request_history_diff();
        }
        changed
    }

    fn ensure_history_file_selected(&mut self) {
        if self.history.detail.tree.selected_file().is_none()
            && let Some(path) = self
                .history
                .entries
                .get(self.history.selected)
                .and_then(|entry| entry.files.first())
        {
            self.history.detail.tree.select_file(&path.path);
        }
    }

    fn clear_history_diff(&mut self) {
        if self.view == View::History || self.diff.loaded().and_then(LoadedDiff::commit).is_some() {
            self.diff.open(DiffPreview::Empty);
            self.notes.active = None;
            self.notes.pending_delete = false;
        }
        self.history.detail.diff_request = None;
    }

    pub(in crate::app::history) fn edit_history_message(&mut self) -> bool {
        let Some(entry) = self.history.entries.get(self.history.selected) else {
            return false;
        };
        if entry.parents.len() > 1 {
            self.chrome.message = Some("git history cannot reword merge commits".into());
            return true;
        }
        let (id, message) = (entry.id.clone(), entry.message.clone());
        let Some(command) = self.editor_command() else {
            return true;
        };
        self.context.effects.push(Effect::EditText {
            command,
            text: message.clone(),
            target: EditTarget::Commit {
                id,
                previous_message: message,
            },
        });
        true
    }
}
