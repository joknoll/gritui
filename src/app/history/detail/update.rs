use super::DiffRequest;
use crate::app::keymap;
use crate::app::keymap::DetailKey;
use crate::app::keymap::HistoryDiffKey;
use crate::app::keymap::Nav;
use crate::app::{
    Effect, SyntaxTarget, View,
    diff::{self, DiffPreview, DiffTarget, LoadedDiff},
    history::HistoryFocus,
    input::Foreground,
    update::EditTarget,
    update::Reducer,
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

impl Reducer<'_> {
    pub(in crate::app::history) fn handle_history_detail_key(&mut self, key: KeyEvent) -> bool {
        if self.app.history.detail.source_open() {
            return self.handle_history_source_key(key);
        }
        let action = keymap::history_detail(key);
        if let Some(DetailKey::NextPane | DetailKey::PreviousPane) = action {
            let backwards = matches!(action, Some(DetailKey::PreviousPane));
            self.app.history.detail.focus = match (self.app.history.detail.focus, backwards) {
                (HistoryFocus::Files, false) | (HistoryFocus::Commit, true) => HistoryFocus::Diff,
                (HistoryFocus::Diff, false) | (HistoryFocus::Files, true) => HistoryFocus::Commit,
                _ => HistoryFocus::Files,
            };
            self.app.diff.fullscreen = false;
            self.app.chrome.pending_g = false;
            if self.app.history.detail.focus == HistoryFocus::Diff {
                self.request_history_diff();
            }
            return true;
        }
        if self.app.history.detail.focus == HistoryFocus::Diff {
            return self.handle_history_diff_key(key);
        }
        match action {
            Some(DetailKey::Back) => {
                if self.app.history.detail.focus == HistoryFocus::Commit {
                    self.app.history.detail.focus = HistoryFocus::Files;
                } else {
                    self.app.history.detail.open = false;
                }
                self.app.chrome.pending_g = false;
                return true;
            }
            Some(DetailKey::Reword) => return self.edit_history_message(),
            _ => {}
        }
        let pending_g = std::mem::take(&mut self.app.chrome.pending_g);
        if self.app.history.detail.focus == HistoryFocus::Commit {
            return self.scroll_commit_message(action, pending_g);
        }
        let tree_height = self.metrics.history_tree_height.unwrap_or(0);
        let movement = match action {
            Some(DetailKey::Move(Nav::Down)) => MoveSelection::Down,
            Some(DetailKey::Move(Nav::Up)) => MoveSelection::Up,
            Some(DetailKey::Move(Nav::PageDown)) => MoveSelection::PageDown(tree_height),
            Some(DetailKey::Move(Nav::PageUp)) => MoveSelection::PageUp(tree_height),
            Some(DetailKey::Move(Nav::Top)) => MoveSelection::Top,
            Some(DetailKey::Move(Nav::Bottom)) => MoveSelection::End,
            Some(DetailKey::Move(Nav::GPrefix)) if pending_g => MoveSelection::Top,
            Some(DetailKey::Move(Nav::GPrefix)) => {
                self.app.chrome.pending_g = true;
                return true;
            }
            Some(DetailKey::Move(Nav::Left)) => MoveSelection::Left,
            Some(DetailKey::Move(Nav::Right) | DetailKey::Open)
                if self.app.history.detail.tree.selected_file().is_some() =>
            {
                self.request_history_diff();
                self.app.history.detail.focus = HistoryFocus::Diff;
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
        let (height, max_scroll) = self.metrics.history_commit_viewport;
        let old = self.app.history.detail.commit_scroll;
        let page = height.saturating_sub(1).max(1);
        self.app.history.detail.commit_scroll = match action {
            Some(DetailKey::Move(Nav::Down)) => old.saturating_add(1),
            Some(DetailKey::Move(Nav::Up)) => old.saturating_sub(1),
            Some(DetailKey::Move(Nav::PageDown)) => old.saturating_add(page),
            Some(DetailKey::Move(Nav::PageUp)) => old.saturating_sub(page),
            Some(DetailKey::Move(Nav::Top)) => 0,
            Some(DetailKey::Move(Nav::Bottom)) => max_scroll,
            Some(DetailKey::Move(Nav::GPrefix)) if pending_g => 0,
            Some(DetailKey::Move(Nav::GPrefix)) => {
                self.app.chrome.pending_g = true;
                return true;
            }
            _ => return false,
        }
        .min(max_scroll);
        self.app.history.detail.commit_scroll != old
    }

    pub(in crate::app) fn handle_history_diff_key(&mut self, key: KeyEvent) -> bool {
        match keymap::history_diff(key) {
            Some(HistoryDiffKey::ViewSource) => self.open_commit_source(),
            Some(HistoryDiffKey::Back) => {
                if self.app.diff.fullscreen {
                    self.app.diff.fullscreen = false;
                } else {
                    self.app.history.detail.focus = HistoryFocus::Files;
                }
                true
            }
            Some(HistoryDiffKey::Fullscreen) => {
                self.app.diff.fullscreen = true;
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
            .app
            .history
            .selected_entry()
            .map(|entry| entry.id.clone())
        else {
            self.clear_history_diff();
            return false;
        };
        let Some(path) = self
            .app
            .history
            .detail
            .tree
            .selected_file()
            .map(|(path, _)| storage_string(path))
        else {
            self.clear_history_diff();
            return false;
        };
        if let Some(diff) = self.app.diff.loaded()
            && diff.commit() == Some((&id, &path))
        {
            // The highlight is dropped when another view's job replaces it or its reply
            // arrives elsewhere, so a shown diff without one asks again; repeats hit the cache.
            if diff.syntax.is_empty()
                && let Some(revision) = diff.commit_revision()
            {
                let target = SyntaxTarget::History {
                    generation: self.app.refresh.generation,
                    revision,
                    id,
                    path: path.clone(),
                };
                let job = diff::syntax_job(target, &path, &diff.file);
                self.effects.push(Effect::Highlight(job));
            }
            return true;
        }
        let generation = self.app.refresh.generation;
        if self
            .app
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
        let revision = self.app.history.detail.diff_revision.wrapping_add(1);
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
        self.app.history.detail.diff_revision = revision;
        self.app.history.detail.diff_request = Some(DiffRequest {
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
        // The matching revision has answered even if its payload is no longer applicable.
        let Some(request) = self
            .app
            .history
            .detail
            .diff_request
            .take_if(|request| request.revision == revision)
        else {
            return false;
        };
        let loading_may_be_visible = self.app.view == View::History
            && self.app.history.detail.open
            && !self.app.history.branches.open;
        if request.generation != self.app.refresh.generation
            || request.id != id
            || request.path != path
        {
            return loading_may_be_visible;
        }
        let selected = self.app.view == View::History
            && self
                .app
                .history
                .selected_entry()
                .is_some_and(|entry| entry.id == id)
            && self
                .app
                .history
                .detail
                .tree
                .selected_file()
                .is_some_and(|(file, _)| file == storage_bytes(&path).as_ref());
        if !selected {
            return loading_may_be_visible;
        }
        match result {
            Ok(diff) => {
                let target = SyntaxTarget::History {
                    generation: self.app.refresh.generation,
                    revision,
                    id: id.clone(),
                    path: path.clone(),
                };
                let job = diff::syntax_job(target, &path, &diff);
                self.effects.push(Effect::Highlight(job));
                self.app.diff.open(DiffPreview::loaded(
                    DiffTarget::Commit { revision, id, path },
                    diff,
                ));
            }
            Err(error) => {
                self.app.diff.open(DiffPreview::Empty);
                self.app.chrome.message = Some(error_summary(&error));
            }
        }
        true
    }

    pub(in crate::app::history) fn sync_history_tree(&mut self) {
        let id = self
            .app
            .history
            .selected_entry()
            .map(|entry| entry.id.clone());
        let changed = self.app.history.detail.id != id;
        if changed {
            // Delayed pages or searches can move the selection with the action menu open.
            if matches!(self.app.foreground, Foreground::HistoryActions(_)) {
                self.app.foreground = Foreground::None;
            }
            self.app.history.detail.id = id;
            self.app.history.detail.commit_scroll = 0;
            if self
                .app
                .diff
                .loaded()
                .and_then(LoadedDiff::commit)
                .is_some()
                || self.app.history.detail.diff_request.is_some()
            {
                self.clear_history_diff();
            }
        }
        let history = &mut self.app.history;
        let paths = history
            .rows
            .get(history.selected)
            .into_iter()
            .flat_map(|row| &row.entry.files)
            .map(|file| (file.path.clone(), file.status));
        history.detail.tree.replace(paths, Expansion::Expanded);
        if changed {
            self.ensure_history_file_selected();
        }
        if self.app.history.detail.open && self.app.view == View::History {
            self.request_history_diff();
        }
    }

    fn move_history_file(&mut self, direction: MoveSelection) -> bool {
        let changed = self.app.history.detail.tree.move_selection(direction);
        if changed {
            self.request_history_diff();
        }
        changed
    }

    fn ensure_history_file_selected(&mut self) {
        let history = &mut self.app.history;
        if history.detail.tree.selected_file().is_none()
            && let Some(path) = history
                .rows
                .get(history.selected)
                .and_then(|row| row.entry.files.first())
        {
            history.detail.tree.select_file(&path.path);
        }
    }

    fn clear_history_diff(&mut self) {
        self.app.history.detail.source = None;
        if self.app.view == View::History
            || self
                .app
                .diff
                .loaded()
                .and_then(LoadedDiff::commit)
                .is_some()
        {
            self.app.diff.open(DiffPreview::Empty);
            self.app.notes.active = None;
            self.app.notes.pending_delete = false;
        }
        self.app.history.detail.diff_request = None;
    }

    pub(in crate::app::history) fn edit_history_message(&mut self) -> bool {
        let Some(entry) = self.app.history.selected_entry() else {
            return false;
        };
        if entry.parents.len() > 1 {
            self.app.chrome.message = Some("git history cannot reword merge commits".into());
            return true;
        }
        let (id, message) = (entry.id.clone(), entry.message.clone());
        let Some(command) = self.editor_command() else {
            return true;
        };
        self.effects.push(Effect::EditText {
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
