use crate::app::{
    App,
    notes::NoteEditor,
    review::{Anchor, Side, Target, source_line},
};
use crate::app::{Effect, SyntaxJob, SyntaxTarget, diff};
use crate::error_summary::error_summary;
use crate::path_tree::MoveSelection;
use crate::repository::{Command, FileDiff};
use crate::{
    path_tree::Expansion,
    repository::tracked_file::{Content, FileLoad as FilesCompletion, Mode},
};
use crossterm::event::{KeyCode, KeyEvent};
use grit_lib::{
    index::worktree_path_from_index_rel,
    repo_relpath::{storage_bytes, storage_string},
};
use std::path::Path;

impl App {
    pub(in crate::app) fn complete_files(&mut self, completion: FilesCompletion) -> bool {
        match completion {
            FilesCompletion::Loaded {
                request,
                paths,
                path,
                content,
            } if request == self.files.request => {
                self.files.visual = None;
                self.files.tree.replace(
                    paths.into_iter().map(|path| (path, ())),
                    Expansion::Collapsed,
                );
                if let Some(path) = &path
                    && request.mode == Mode::Source
                {
                    let source = match &content {
                        Content::Source(source) => Some((source.lines.as_slice(), source.snapshot)),
                        _ => None,
                    };
                    self.review.reconcile_source(&storage_string(path), source);
                }
                for note in &mut self.review.draft.notes {
                    if let Target::Source { path, .. } = &note.target
                        && !self.files.tree.contains_file(&storage_bytes(path))
                    {
                        note.stale = true;
                        if let Some(anchor) = &mut note.anchor {
                            anchor.stale = true;
                        }
                    }
                }
                if let Some((file, ())) = self.files.tree.selected_file() {
                    if Some(file) != path.as_deref() {
                        // The tracked set changed under the requested path. Reload the
                        // file at the restored visual position, not the worker's fallback.
                        self.reload_files();
                        return true;
                    }
                    if let Content::Source(source) = &content {
                        self.context.effects.push(Effect::Highlight(SyntaxJob {
                            target: SyntaxTarget::Source {
                                request: request.clone(),
                                path: file.to_vec(),
                                snapshot: source.snapshot,
                            },
                            path: worktree_path_from_index_rel(Path::new(""), file),
                            text: source.text.clone(),
                        }));
                    }
                    self.files.path = path.as_deref().map(storage_string);
                    self.files.content = content;
                } else {
                    self.files.path = None;
                    self.files.content = Content::Unavailable("Select a tracked file".into());
                }
                self.files.selected = self.files.selected.min(self.files.len().saturating_sub(1));
                if request.mode == Mode::History {
                    self.files.history_selected = self
                        .files
                        .history_selected
                        .min(self.files.len().saturating_sub(1));
                    self.request_file_history_diff();
                }
                true
            }
            FilesCompletion::Failed { request, error } if request == self.files.request => {
                self.files.content = Content::Unavailable(error_summary(&error));
                true
            }
            _ => false,
        }
    }

    pub(in crate::app) fn handle_files_key(&mut self, key: KeyEvent) -> bool {
        if self.files.request.mode == Mode::History {
            return self.handle_file_history_key(key);
        }
        let g = std::mem::take(&mut self.files.pending_g);
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => self.files.source_focus = !self.files.source_focus,
            KeyCode::Esc => {
                self.files.source_focus = false;
                self.files.visual = None;
            }
            KeyCode::Char('R') => self.reload_files(),
            KeyCode::Char('H' | 'b' | 's') => {
                if key.code == KeyCode::Char('H') {
                    if self.files.tree.selected_file().is_none() {
                        return false;
                    }
                    self.files.source_focus = false;
                    self.files.history_selected = 0;
                }
                self.files.request.mode = match key.code {
                    KeyCode::Char('H') => Mode::History,
                    KeyCode::Char('b') => Mode::Blame,
                    _ => Mode::Source,
                };
                self.files.selected = 0;
                self.reload_files();
            }
            KeyCode::Char('C') => return self.open_source_note(true),
            KeyCode::Char('n') => return self.open_source_note(false),
            KeyCode::Char('v')
                if self.files.source_focus && self.files.request.mode == Mode::Source =>
            {
                self.files.visual = self.files.visual.xor(Some(self.files.selected));
            }
            KeyCode::Char('e') => return self.edit_selected_note(),
            KeyCode::Char('E') if self.files.request.mode == Mode::Source => {
                return self.edit_note_externally();
            }
            KeyCode::Char('u') => self.review.undo(),
            KeyCode::Char('y') => return self.copy_review(),
            _ if !self.files.source_focus => {
                let movement = match key.code {
                    KeyCode::Char('G') => MoveSelection::End,
                    KeyCode::Char('g') if g => MoveSelection::Top,
                    KeyCode::Char('g') => {
                        self.files.pending_g = true;
                        return true;
                    }
                    KeyCode::Down | KeyCode::Char('j') => MoveSelection::Down,
                    KeyCode::Up | KeyCode::Char('k') => MoveSelection::Up,
                    KeyCode::Left | KeyCode::Char('h') => MoveSelection::Left,
                    KeyCode::Right | KeyCode::Char('l') | KeyCode::Enter => MoveSelection::Right,
                    _ => return false,
                };
                let previous = self
                    .files
                    .tree
                    .selected_file()
                    .map(|(path, ())| path.to_vec());
                let moved = self.files.tree.move_selection(movement);
                let selected = self.files.tree.selected_file().map(|(path, ())| path);
                if selected != previous.as_deref() {
                    self.files.selected = 0;
                    self.files.horizontal = 0;
                    if selected.is_some() {
                        self.reload_files();
                    } else {
                        self.files.request.revision = self.files.request.revision.wrapping_add(1);
                        self.files.path = None;
                        self.files.content = Content::Unavailable("Select a tracked file".into());
                        self.files.syntax.clear();
                    }
                } else if !moved
                    && matches!(
                        key.code,
                        KeyCode::Right | KeyCode::Char('l') | KeyCode::Enter
                    )
                {
                    self.files.source_focus = true;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.files.selected = self.files.selected.saturating_add(1);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.files.selected = self.files.selected.saturating_sub(1);
            }
            KeyCode::PageDown => self.files.selected = self.files.selected.saturating_add(10),
            KeyCode::PageUp => self.files.selected = self.files.selected.saturating_sub(10),
            KeyCode::Char('G') => self.files.selected = self.files.len().saturating_sub(1),
            KeyCode::Char('g') => {
                if g {
                    self.files.selected = 0;
                } else {
                    self.files.pending_g = true;
                }
            }
            KeyCode::Left | KeyCode::Char('h') => {
                self.files.horizontal = self.files.horizontal.saturating_sub(4);
            }
            KeyCode::Right | KeyCode::Char('l') => {
                self.files.horizontal = self.files.horizontal.saturating_add(4);
            }
            _ => return false,
        }
        self.files.selected = self.files.selected.min(self.files.len().saturating_sub(1));
        true
    }

    pub(in crate::app) fn request_file_history_diff(&mut self) {
        self.files.visual = None;
        self.files.history_diff_revision = self.files.history_diff_revision.wrapping_add(1);
        self.files.history_diff = None;
        self.files.history_syntax.clear();
        self.files.history_error = None;
        self.files.selected = 0;
        self.files.horizontal = 0;
        let Content::History(entries) = &self.files.content else {
            return;
        };
        let Some(entry) = entries.get(self.files.history_selected) else {
            return;
        };
        let Some(path) = self.files.path.clone() else {
            return;
        };
        if self
            .queue_repository(Command::FileHistoryDiff {
                generation: self.files.history_diff_revision,
                id: entry.id.clone(),
                path,
            })
            .is_err()
        {
            self.files.history_error = Some("Repository queue full; press R to retry".into());
        }
    }

    pub(in crate::app) fn complete_file_history_diff(
        &mut self,
        revision: u64,
        id: &str,
        path: &str,
        result: crate::repository::RepositoryResult<FileDiff>,
    ) -> bool {
        if self.files.request.mode != Mode::History
            || revision != self.files.history_diff_revision
            || self.files.path.as_deref() != Some(path)
        {
            return false;
        }
        let Content::History(entries) = &self.files.content else {
            return false;
        };
        if entries
            .get(self.files.history_selected)
            .is_none_or(|entry| entry.id != id)
        {
            return false;
        }
        match result {
            Ok(diff) => {
                let target = SyntaxTarget::FileHistory {
                    generation: revision,
                    id: id.to_owned(),
                    path: path.to_owned(),
                };
                self.context
                    .effects
                    .push(Effect::Highlight(diff::syntax_job(target, path, &diff)));
                self.files.history_diff = Some(diff);
                self.files.history_syntax.clear();
            }
            Err(error) => self.files.history_error = Some(error_summary(&error)),
        }
        true
    }

    fn handle_file_history_key(&mut self, key: KeyEvent) -> bool {
        let g = std::mem::take(&mut self.files.pending_g);
        match key.code {
            KeyCode::Char('y') => return self.copy_review(),
            KeyCode::Char('N') if self.files.source_focus => {
                return self.open_note(true);
            }
            KeyCode::Char('n') if self.files.source_focus => return self.open_note(false),
            KeyCode::Char('C') if self.files.source_focus => return self.open_file_note(),
            KeyCode::Char('v') if self.files.source_focus => {
                self.files.visual = self.files.visual.xor(Some(self.files.selected));
                return true;
            }
            KeyCode::Char('e') if self.files.source_focus => return self.edit_selected_note(),
            KeyCode::Char('E') if self.files.source_focus => return self.edit_note_externally(),
            KeyCode::Char('u') => {
                self.review.undo();
                return true;
            }
            KeyCode::Esc if self.files.source_focus => {
                self.files.source_focus = false;
                return true;
            }
            KeyCode::Esc | KeyCode::Char('H' | 's' | 'b') => {
                self.files.request.mode = if key.code == KeyCode::Char('b') {
                    Mode::Blame
                } else {
                    Mode::Source
                };
                self.files.source_focus = false;
                self.files.selected = 0;
                self.reload_files();
                return true;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.files.source_focus = !self.files.source_focus;
                return true;
            }
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right if !self.files.source_focus => {
                self.files.source_focus = true;
                return true;
            }
            KeyCode::Char('R') => {
                self.reload_files();
                return true;
            }
            KeyCode::Char('h') | KeyCode::Left if self.files.source_focus => {
                self.files.horizontal = self.files.horizontal.saturating_sub(4);
                return true;
            }
            KeyCode::Char('l') | KeyCode::Right if self.files.source_focus => {
                self.files.horizontal = self.files.horizontal.saturating_add(4);
                return true;
            }
            _ => {}
        }
        let len = if self.files.source_focus {
            self.files.history_diff.as_ref().map_or(0, |diff| {
                diff.hunks.iter().map(|hunk| hunk.lines.len()).sum()
            })
        } else {
            self.files.len()
        };
        let selection = if self.files.source_focus {
            &mut self.files.selected
        } else {
            &mut self.files.history_selected
        };
        let previous = *selection;
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => *selection = selection.saturating_add(1),
            KeyCode::Up | KeyCode::Char('k') => *selection = selection.saturating_sub(1),
            KeyCode::PageDown => *selection = selection.saturating_add(10),
            KeyCode::PageUp => *selection = selection.saturating_sub(10),
            KeyCode::Char('G') => *selection = len.saturating_sub(1),
            KeyCode::Char('g') if g => *selection = 0,
            KeyCode::Char('g') => {
                self.files.pending_g = true;
                return true;
            }
            _ => return false,
        }
        *selection = (*selection).min(len.saturating_sub(1));
        if previous != *selection && !self.files.source_focus {
            self.request_file_history_diff();
        }
        true
    }

    pub(in crate::app) fn open_source_note(&mut self, file: bool) -> bool {
        if self.files.request.mode != Mode::Source {
            return false;
        }
        let Some(path) = self.files.path.clone() else {
            return false;
        };
        let (range, anchor) = if file {
            (None, None)
        } else {
            if !self.files.source_focus {
                return false;
            }
            let Content::Source(source) = &self.files.content else {
                return false;
            };
            if source.lines.is_empty() {
                return false;
            }
            let selected = self.files.selected;
            let visual = self.files.visual.unwrap_or(selected);
            let start = visual.min(selected);
            let end = visual.max(selected);
            let Some(excerpt) = source.lines.get(start..=end) else {
                self.chrome.message =
                    Some("Selection is no longer available; clear it and select again".into());
                return true;
            };
            let anchor = Anchor {
                path: path.clone(),
                side: Side::New,
                start: source_line(start),
                end: source_line(end),
                excerpt: excerpt.join("\n"),
                excerpt_offset: 0,
                context_before: start
                    .checked_sub(1)
                    .and_then(|i| source.lines.get(i))
                    .cloned(),
                context_after: source.lines.get(end + 1).cloned(),
                snapshot: source.snapshot,
                stale: false,
            };
            (Some((anchor.start, anchor.end)), Some(anchor))
        };
        self.files.visual = None;
        self.notes.editor = Some(NoteEditor::new(
            None,
            Target::Source { path, range },
            anchor,
            String::new(),
        ));
        true
    }
}
