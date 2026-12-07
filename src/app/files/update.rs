use crate::app::keymap;
use crate::app::keymap::FilesKey;
use crate::app::keymap::Nav;
use crate::app::keymap::ReviewKey;
use crate::app::{Effect, SyntaxJob, SyntaxTarget, diff};
use crate::app::{input::Foreground, notes::NoteEditor, review::Target, update::Reducer};
use crate::paths::MoveSelection;
use crate::report::error_summary;
use crate::repository::{FileDiff, RepositoryResult};
use crate::{
    paths::Expansion,
    repository::files::{Content, FileLoad as FilesCompletion, Mode},
};
use crossterm::event::KeyEvent;

use crate::repository::path::{storage_bytes, storage_string, worktree_path_from_index_rel};
use std::path::Path;

/// Lines moved by PageUp/PageDown in Files panes.
const PAGE_ROWS: isize = 10;
/// Columns a Files pane scrolls sideways per `h`/`l`.
const HORIZONTAL_COLUMNS: isize = 4;

impl Reducer<'_> {
    pub(in crate::app) fn complete_files(&mut self, completion: FilesCompletion) -> bool {
        match completion {
            FilesCompletion::Loaded {
                request,
                paths,
                path,
                content,
            } if request == self.app.files.request => {
                self.app.files.visual = None;
                self.app.files.tree.replace(
                    paths.into_iter().map(|path| (path, ())),
                    Expansion::Collapsed,
                );
                let tree = &self.app.files.tree;
                if let Foreground::FileFinder(finder) = &mut self.app.foreground {
                    finder.refilter(tree, true);
                }
                self.app
                    .review
                    .mark_untracked_sources(|path| tree.contains_file(&storage_bytes(path)));
                if let Some((file, ())) = self.app.files.tree.selected_file() {
                    if Some(file) != path.as_deref() {
                        // The tracked set changed under the requested path. Reload the
                        // file at the restored visual position, not the worker's fallback.
                        self.reload_files();
                        return true;
                    }
                    if request.mode == Mode::Source {
                        let source = match &content {
                            Content::Source(source) => Some(source.lines.as_slice()),
                            Content::History(_) | Content::Unavailable(_) => None,
                        };
                        self.app
                            .review
                            .reconcile_source(&storage_string(file), source);
                    }
                    if let Content::Source(source) = &content {
                        self.effects.push(Effect::Highlight(SyntaxJob {
                            target: SyntaxTarget::Source {
                                request: request.clone(),
                                path: file.to_vec(),
                                snapshot: source.snapshot,
                            },
                            path: worktree_path_from_index_rel(Path::new(""), file),
                            text: source.text.clone(),
                        }));
                    }
                    self.app.files.load(file.to_vec(), content);
                } else {
                    self.app.files.show_empty();
                }
                self.app.files.set_selected(self.app.files.selected());
                if request.mode == Mode::History {
                    self.app
                        .files
                        .set_history_selected(self.app.files.history_selected());
                    self.request_file_history_diff();
                }
                true
            }
            FilesCompletion::Failed { request, error } if request == self.app.files.request => {
                self.app.files.load_failed(error_summary(&error));
                true
            }
            FilesCompletion::Loaded { .. } | FilesCompletion::Failed { .. } => false,
        }
    }

    pub(in crate::app) fn handle_files_key(&mut self, key: KeyEvent) -> bool {
        if self.app.files.request.mode == Mode::History {
            return self.handle_file_history_key(key);
        }
        let g = std::mem::take(&mut self.app.chrome.pending_g);
        let Some(action) = keymap::files(key) else {
            return false;
        };
        match action {
            FilesKey::Find => {
                if self.app.files.source_focus {
                    return false;
                }
                let mut finder = super::FileFinder::default();
                finder.refilter(&self.app.files.tree, false);
                self.app.foreground = Foreground::FileFinder(finder);
                return true;
            }
            FilesKey::SwitchPane => self.app.files.source_focus = !self.app.files.source_focus,
            FilesKey::Back => {
                self.app.files.source_focus = false;
                self.app.files.visual = None;
            }
            FilesKey::Reload => self.reload_files(),
            FilesKey::ShowHistory => {
                if self.app.files.tree.selected_file().is_none() {
                    return false;
                }
                self.app.files.source_focus = false;
                self.app.files.set_history_selected(0);
                self.show_files_mode(Mode::History);
            }
            FilesKey::ShowSource => self.show_files_mode(Mode::Source),
            FilesKey::Review(review) => return self.apply_review_key(review),
            FilesKey::Move(nav) if !self.app.files.source_focus => {
                return self.move_files_tree(nav, g);
            }
            FilesKey::Open if !self.app.files.source_focus => {
                return self.move_files_tree(Nav::Right, g);
            }
            FilesKey::Move(nav) => {
                if !self.move_files_cursor(nav, g, false) {
                    return false;
                }
            }
            FilesKey::Open => return false,
        }
        self.app.files.set_selected(self.app.files.selected());
        true
    }

    pub(in crate::app) fn handle_file_finder_key(&mut self, key: KeyEvent) -> bool {
        use keymap::{FileFinderKey, LineKey, TextEdit};
        let Foreground::FileFinder(finder) = &mut self.app.foreground else {
            return false;
        };
        let Some(action) = keymap::file_finder(key) else {
            return false;
        };
        match action {
            FileFinderKey::Input(LineKey::Cancel) => self.app.foreground = Foreground::None,
            FileFinderKey::Input(LineKey::Submit) => {
                let Some(path) = finder.matches.get(finder.selected) else {
                    return false;
                };
                self.app.files.tree.select_file(path);
                self.app.files.reset_preview_cursor();
                self.app.foreground = Foreground::None;
                self.reload_files();
            }
            FileFinderKey::Input(LineKey::Edit(TextEdit::Insert(ch))) => {
                finder.query.push(ch);
                finder.refilter(&self.app.files.tree, false);
            }
            FileFinderKey::Input(LineKey::Edit(TextEdit::Backspace)) => {
                finder.query.pop();
                finder.refilter(&self.app.files.tree, false);
            }
            FileFinderKey::Up => finder.selected = finder.selected.saturating_sub(1),
            FileFinderKey::Down => {
                finder.selected = finder
                    .selected
                    .saturating_add(1)
                    .min(finder.matches.len().saturating_sub(1));
            }
            FileFinderKey::Input(LineKey::Edit(_)) => return false,
        }
        true
    }

    pub(in crate::app) fn paste_file_finder(&mut self, text: &str) -> bool {
        let Foreground::FileFinder(finder) = &mut self.app.foreground else {
            return false;
        };
        finder.query.push_str(text);
        finder.refilter(&self.app.files.tree, false);
        true
    }

    fn show_files_mode(&mut self, mode: Mode) {
        self.app.files.request.mode = mode;
        self.app.files.set_selected(0);
        self.reload_files();
    }

    fn move_files_tree(&mut self, nav: Nav, g: bool) -> bool {
        let movement = match nav {
            Nav::Bottom => MoveSelection::End,
            Nav::GPrefix if g => MoveSelection::Top,
            Nav::GPrefix => {
                self.app.chrome.pending_g = true;
                return true;
            }
            Nav::Down => MoveSelection::Down,
            Nav::Up => MoveSelection::Up,
            Nav::Left => MoveSelection::Left,
            Nav::Right => MoveSelection::Right,
            Nav::Top | Nav::PageUp | Nav::PageDown => return false,
        };
        let previous = self
            .app
            .files
            .tree
            .selected_file()
            .map(|(path, ())| path.to_vec());
        let moved = self.app.files.tree.move_selection(movement);
        let selected = self.app.files.tree.selected_file().map(|(path, ())| path);
        if selected != previous.as_deref() {
            let has_file = selected.is_some();
            self.app.files.reset_preview_cursor();
            if has_file {
                self.reload_files();
            } else {
                self.app.files.deselect();
            }
        } else if !moved && matches!(movement, MoveSelection::Right) {
            self.app.files.source_focus = true;
        }
        self.app.files.set_selected(self.app.files.selected());
        true
    }

    fn request_file_history_diff(&mut self) {
        let Some(request) = self.app.files.prepare_history_diff() else {
            return;
        };
        let accepted = self.queue_repository(request.command()).is_ok();
        self.app.files.record_history_dispatch(request, accepted);
    }

    pub(in crate::app) fn complete_file_history_diff(
        &mut self,
        revision: u64,
        id: &str,
        path: &str,
        result: RepositoryResult<FileDiff>,
    ) -> bool {
        if !self
            .app
            .files
            .finish_history_diff(revision, id, path, result)
        {
            return false;
        }
        if let Some(loaded) = self.app.files.history_diff() {
            let target = SyntaxTarget::FileHistory {
                revision,
                id: id.to_owned(),
                path: path.to_owned(),
            };
            let job = diff::syntax_job(target, path, &loaded.file);
            self.effects.push(Effect::Highlight(job));
        }
        true
    }

    fn handle_file_history_key(&mut self, key: KeyEvent) -> bool {
        let g = std::mem::take(&mut self.app.chrome.pending_g);
        let action = keymap::files(key);
        let source_focus = self.app.files.source_focus;
        match action {
            Some(FilesKey::Review(ReviewKey::CopyReview)) => return self.copy_review(),
            Some(FilesKey::Review(review)) if source_focus => return self.apply_review_key(review),
            Some(FilesKey::Back) if source_focus => {
                self.app.files.source_focus = false;
                return true;
            }
            Some(FilesKey::Back | FilesKey::ShowHistory | FilesKey::ShowSource) => {
                self.app.files.source_focus = false;
                self.show_files_mode(Mode::Source);
                return true;
            }
            Some(FilesKey::SwitchPane) => {
                self.app.files.source_focus = !source_focus;
                return true;
            }
            Some(FilesKey::Open | FilesKey::Move(Nav::Right)) if !source_focus => {
                self.app.files.source_focus = true;
                return true;
            }
            Some(FilesKey::Reload) => {
                self.reload_files();
                return true;
            }
            Some(FilesKey::Move(nav)) => return self.move_files_cursor(nav, g, !source_focus),
            _ => {}
        }
        false
    }

    fn move_files_cursor(&mut self, nav: Nav, g: bool, history_list: bool) -> bool {
        let (row, len) = if history_list {
            (
                self.app.files.history_selected(),
                self.app.files.history_entries().len(),
            )
        } else {
            (self.app.files.selected(), self.app.files.preview_len())
        };
        let next = match nav {
            Nav::Down => row.saturating_add(1),
            Nav::Up => row.saturating_sub(1),
            Nav::PageDown => row.saturating_add_signed(PAGE_ROWS),
            Nav::PageUp => row.saturating_add_signed(-PAGE_ROWS),
            Nav::Bottom => len.saturating_sub(1),
            Nav::GPrefix if g => 0,
            Nav::GPrefix => {
                self.app.chrome.pending_g = true;
                return true;
            }
            Nav::Left if !history_list => {
                self.app.files.scroll_preview(-HORIZONTAL_COLUMNS);
                return true;
            }
            Nav::Right if !history_list => {
                self.app.files.scroll_preview(HORIZONTAL_COLUMNS);
                return true;
            }
            Nav::Top | Nav::Left | Nav::Right => return false,
        };
        if history_list {
            if self.app.files.set_history_selected(next) {
                self.request_file_history_diff();
            }
        } else {
            self.app.files.set_selected(next);
        }
        true
    }

    /// Opens a note on the Files source; callers have checked that Source is shown.
    pub(in crate::app) fn open_source_note(&mut self, file: bool) -> bool {
        let Some(path) = self.app.files.path().map(str::to_owned) else {
            return false;
        };
        let target = if file {
            Target::SourceFile { path }
        } else {
            if !self.app.files.source_focus {
                return false;
            }
            let Some(loaded) = self.app.files.source() else {
                return false;
            };
            let lines = &loaded.source.lines;
            if lines.is_empty() {
                return false;
            }
            let selected = self.app.files.selected();
            let visual = self.app.files.visual.unwrap_or(selected);
            let start = visual.min(selected);
            let end = visual.max(selected);
            let Some(target) = Target::source_lines(path, lines, start, end) else {
                self.app.chrome.message =
                    Some("Selection is no longer available; clear it and select again".into());
                return true;
            };
            target
        };
        self.app.files.visual = None;
        self.app.foreground = Foreground::NoteEditor(NoteEditor::new(None, target, String::new()));
        true
    }
}
