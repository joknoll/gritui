use super::state::{NoteAction, NoteChooser};
use crate::app::input::Foreground;
use crate::app::keymap;
use crate::app::keymap::ConfirmKey;
use crate::app::keymap::MenuKey;
use crate::app::keymap::NoteEditorKey;
use crate::app::keymap::NoteJump;
use crate::app::keymap::NoteKey;
use crate::app::keymap::ReviewKey;
use crate::app::review;
use crate::app::update::Reducer;
use crate::app::{
    App, View,
    diff::HunkDirection,
    notes::NoteEditor,
    review::{Target, line_anchor, source_line},
};
use crate::repository::files::Mode;
use crate::repository::{DiffLineType, FileDiff};
use crossterm::event::KeyEvent;

impl App {
    fn note_matches_location(&self, note: &review::Note) -> bool {
        if self.view == View::Files {
            if self.files.request.mode == Mode::Source {
                return note.target.source_location().is_some_and(|(path, range)| {
                    Some(path) == self.files.path()
                        && range.is_none_or(|range| {
                            self.files.source_focus
                                && source_line(self.files.selected())
                                    .is_some_and(|number| range.contains(number))
                        })
                });
            }
            if !self.files.source_focus {
                return false;
            }
        }
        let Some(current_path) = self.review_diff_path() else {
            return false;
        };
        if note.target.diff_path() != Some(&current_path) {
            return false;
        }
        matches!(note.target, Target::File { .. })
            || self.selected_review_line().is_some_and(|line| {
                let (side, number) = line_anchor(line);
                note.target.covers(side, number)
            })
    }

    pub(in crate::app) fn matching_note_ids(&self) -> Vec<u64> {
        let mut ids = self
            .review
            .notes()
            .iter()
            .filter(|note| self.note_matches_location(note))
            .map(|note| note.id)
            .collect::<Vec<_>>();
        if let Some(active) = self.notes.active
            && !ids.contains(&active)
            && self.note_positions().iter().any(|(_, id)| *id == active)
        {
            ids.push(active);
        }
        ids
    }

    pub(in crate::app) fn note_positions(&self) -> Vec<(usize, u64)> {
        if self.view == View::Files && self.files.request.mode == Mode::Source {
            return self
                .review
                .notes()
                .iter()
                .filter_map(|note| {
                    let (path, range) = note.target.source_location()?;
                    if Some(path) != self.files.path() {
                        return None;
                    }
                    // A stale comment beyond the current source still lands on the last row.
                    let last_row = self.files.preview_len().saturating_sub(1);
                    let row = range.map_or(0, |range| {
                        range
                            .bounds()
                            .1
                            .checked_sub(1)
                            .and_then(|row| usize::try_from(row).ok())
                            .map_or(last_row, |row| row.min(last_row))
                    });
                    Some((row, note.id))
                })
                .collect();
        }
        let Some(path) = self.review_diff_path() else {
            return Vec::new();
        };
        // A note whose line is not in the shown diff sits at the top.
        let lines: Vec<_> = self
            .review_diff()
            .into_iter()
            .flat_map(FileDiff::diff_lines)
            .collect();
        self.review
            .notes()
            .iter()
            .filter_map(|note| {
                if note.target.diff_path() != Some(&path) {
                    return None;
                }
                let index = lines.iter().position(|line| match &note.target {
                    Target::Lines { lines, .. } => {
                        let (side, range) = lines.location();
                        line_anchor(line) == (side, Some(range.bounds().1))
                    }
                    Target::File { .. } => true,
                    Target::SourceFile { .. } | Target::SourceLines { .. } => false,
                });
                Some((index.unwrap_or(0), note.id))
            })
            .collect()
    }
}

impl Reducer<'_> {
    /// Inserts pasted text that `handle_paste` has already normalized.
    pub(in crate::app) fn paste_note(&mut self, text: &str) -> bool {
        let Some(editor) = self.app.foreground.note_editor_mut() else {
            return false;
        };
        if editor.discard_confirmation {
            return false;
        }
        editor.insert(text);
        true
    }

    /// Note commands shared by the Status diff, the History diff and file history.
    pub(in crate::app) fn apply_review_key(&mut self, key: ReviewKey) -> bool {
        match key {
            ReviewKey::NoteLines => self.open_note(),
            ReviewKey::NoteFile => self.open_file_note(),
            ReviewKey::ToggleVisual => self.app.toggle_preview_range(),
            ReviewKey::EditNote => self.choose_note(NoteAction::Edit),
            ReviewKey::EditNoteExternally => self.edit_note_externally(),
            ReviewKey::CopyReview => self.copy_review(),
        }
    }

    pub(in crate::app) fn handle_note_shortcut(&mut self, key: KeyEvent) -> Option<bool> {
        // Status and Files source take note keys from either pane; History only from its diff.
        let note_context = self.app.preview_focused()
            || self.app.view == View::Status
            || self.app.view == View::Files && self.app.files.request.mode == Mode::Source;
        let delete = std::mem::take(&mut self.app.notes.pending_delete);
        if delete && self.app.chrome.message.as_deref() == Some("d again to delete comment") {
            self.app.chrome.message = None;
        }
        let direction = self.app.notes.pending_navigation.take();
        if !note_context {
            self.app.notes.active = None;
            if direction.is_some() {
                return Some(true);
            }
            return None;
        }
        if let Some(direction) = direction {
            // Unknown suffixes are cancelled, never interpreted as commands
            // such as Enter (stage) or p (push).
            return Some(match keymap::note_jump(key) {
                Some(NoteJump::Note) => self.navigate_note(direction),
                Some(NoteJump::Hunk) => self.navigate_note_hunk(direction),
                None => true,
            });
        }
        let action = keymap::note(key);
        if matches!(action, Some(NoteKey::Delete)) {
            if delete {
                return Some(self.choose_note(NoteAction::Delete));
            }
            self.app.notes.pending_delete = true;
            self.app.chrome.message = Some("d again to delete comment".into());
            return Some(true);
        }
        if let Some(NoteKey::Navigate(direction)) = action
            && self.app.preview_focused()
        {
            self.app.notes.pending_navigation = Some(direction);
            return Some(true);
        }
        if !matches!(action, Some(NoteKey::Edit)) {
            self.app.notes.active = None;
        }
        None
    }

    pub(in crate::app) fn choose_note(&mut self, action: NoteAction) -> bool {
        let ids = self.app.matching_note_ids();
        if ids.is_empty() {
            return false;
        }
        if let Some(id) =
            self.app
                .notes
                .active
                .filter(|id| ids.contains(id))
                .or(match ids.as_slice() {
                    [id] => Some(*id),
                    [] | [_, _, ..] => None,
                })
        {
            return self.apply_note_action(id, action);
        }
        self.app.foreground = Foreground::NoteChooser(NoteChooser {
            ids,
            selected: 0,
            action,
        });
        true
    }

    fn apply_note_action(&mut self, id: u64, action: NoteAction) -> bool {
        if matches!(action, NoteAction::Delete) {
            self.app.review.delete(id);
            self.app.notes.active = None;
            self.app.chrome.message = Some("Comment deleted".into());
            return true;
        }
        let Some(note) = self.app.review.notes().iter().find(|note| note.id == id) else {
            return false;
        };
        self.app.foreground = Foreground::NoteEditor(NoteEditor::new(
            Some(id),
            note.target.clone(),
            note.text.clone(),
        ));
        if let Some((index, _)) = self
            .app
            .note_positions()
            .into_iter()
            .find(|(_, note)| *note == id)
        {
            self.app.set_preview_cursor(index);
        }
        if matches!(action, NoteAction::External) {
            self.run_note_external_editor();
        }
        true
    }

    pub(in crate::app) fn run_note_external_editor(&mut self) {
        let Some(command) = self.editor_command() else {
            return;
        };
        let Some(editor) = self.app.foreground.note_editor() else {
            return;
        };
        self.effects.push(crate::app::Effect::EditText {
            command,
            text: editor.text().to_owned(),
            target: crate::app::update::EditTarget::Note,
        });
    }

    pub(in crate::app) fn handle_note_chooser_key(&mut self, key: KeyEvent) -> bool {
        let Foreground::NoteChooser(chooser) = &mut self.app.foreground else {
            return false;
        };
        match keymap::menu(key) {
            Some(MenuKey::Close) => self.app.foreground = Foreground::None,
            Some(MenuKey::Up) => {
                chooser.selected = chooser.selected.saturating_sub(1);
            }
            Some(MenuKey::Down) => {
                if let Some(next) = chooser
                    .selected
                    .checked_add(1)
                    .filter(|&next| next < chooser.ids.len())
                {
                    chooser.selected = next;
                }
            }
            Some(MenuKey::Pick(index)) if index >= chooser.ids.len() => return false,
            Some(choice @ (MenuKey::Choose | MenuKey::Pick(_))) => {
                if let MenuKey::Pick(index) = choice {
                    chooser.selected = index;
                }
                let Some(id) = chooser.ids.get(chooser.selected).copied() else {
                    return false;
                };
                let action = chooser.action;
                self.app.foreground = Foreground::None;
                return self.apply_note_action(id, action);
            }
            None => return false,
        }
        true
    }

    fn navigate_note(&mut self, direction: HunkDirection) -> bool {
        let mut positions = self.app.note_positions();
        positions.sort_unstable();
        let selected = self.app.preview_cursor();
        let active = self
            .app
            .notes
            .active
            .and_then(|id| positions.iter().position(|(_, note)| *note == id));
        let target = match (direction, active) {
            (HunkDirection::Next, Some(active)) => {
                active.checked_add(1).and_then(|index| positions.get(index))
            }
            (HunkDirection::Previous, Some(active)) => {
                active.checked_sub(1).and_then(|index| positions.get(index))
            }
            (HunkDirection::Next, None) => positions.iter().find(|(index, _)| *index >= selected),
            (HunkDirection::Previous, None) => {
                positions.iter().rev().find(|(index, _)| *index <= selected)
            }
        };
        let Some(&(index, id)) = target else {
            self.app.chrome.message = Some("No more comments in this file".into());
            return true;
        };
        self.app.set_preview_cursor(index);
        self.app.notes.active = Some(id);
        self.app.chrome.message = Some("Comment selected · e edit · E editor · dd delete".into());
        true
    }

    /// Moves to the previous or next hunk header of the focused diff.
    fn navigate_note_hunk(&mut self, direction: HunkDirection) -> bool {
        if self.app.view == View::Files && self.app.files.request.mode != Mode::History {
            return false;
        }
        let selected = self.app.preview_cursor();
        let Some(diff) = self.app.review_diff() else {
            return false;
        };
        // The opaque line iterator keeps `self` borrowed until it is dropped.
        let target = {
            let mut headers = diff.diff_lines().enumerate().filter_map(|(index, line)| {
                (line.line_type == DiffLineType::Header).then_some(index)
            });
            match direction {
                HunkDirection::Previous => headers.filter(|&index| index < selected).last(),
                HunkDirection::Next => headers.find(|&index| index > selected),
            }
        };
        let Some(target) = target else {
            return false;
        };
        self.app.set_preview_cursor(target);
        true
    }
}

impl Reducer<'_> {
    pub(in crate::app) fn handle_note_editor_key(&mut self, key: KeyEvent) -> bool {
        let Some(editor) = self.app.foreground.note_editor_mut() else {
            return false;
        };
        if editor.discard_confirmation {
            match keymap::confirm(key) {
                Some(ConfirmKey::Accept) => self.app.foreground = Foreground::None,
                Some(ConfirmKey::Decline | ConfirmKey::Dismiss) => {
                    editor.discard_confirmation = false;
                }
                None => return false,
            }
            return true;
        }
        match keymap::note_editor(key) {
            Some(NoteEditorKey::Close) => {
                if editor.dirty() {
                    editor.discard_confirmation = true;
                } else {
                    self.app.foreground = Foreground::None;
                }
                true
            }
            Some(NoteEditorKey::Save) => self.save_note_editor(),
            Some(NoteEditorKey::Edit(edit)) => {
                editor.edit(edit);
                true
            }
            None => false,
        }
    }

    pub(in crate::app) fn save_note_editor(&mut self) -> bool {
        let Some(mut editor) = self.app.foreground.take_note_editor() else {
            return false;
        };
        if editor.text().trim().is_empty() {
            editor.error = Some("Comment cannot be blank".into());
            self.app.foreground = Foreground::NoteEditor(editor);
            return true;
        }
        let id = editor.id;
        let (text, target) = editor.into_parts();
        if let Some(id) = id {
            self.app.review.edit(id, text);
        } else if let Err(error) = self.app.review.add(text, target) {
            self.app.chrome.message = Some(error.current_context().to_string());
            return true;
        }
        self.app.chrome.message = Some("Comment saved · y copies all comments".into());
        true
    }

    pub(in crate::app) fn open_file_note(&mut self) -> bool {
        if self.app.view == View::Files && self.app.files.request.mode == Mode::Source {
            return self.open_source_note(true);
        }
        let Some(path) = self.app.review_diff_path() else {
            return false;
        };
        self.app.foreground =
            Foreground::NoteEditor(NoteEditor::new(None, Target::File { path }, String::new()));
        true
    }

    pub(in crate::app) fn open_note(&mut self) -> bool {
        if self.app.view == View::Files && self.app.files.request.mode == Mode::Source {
            return self.open_source_note(false);
        }
        let Some(path) = self.app.review_diff_path() else {
            return false;
        };
        let Some(diff) = self.app.review_diff() else {
            return false;
        };
        let (selected, visual) = self.app.preview_rows();
        match review::diff_note(diff, path, selected, visual) {
            Ok(target) => {
                self.app.diff.visual_anchor = None;
                self.app.files.visual = None;
                self.app.foreground =
                    Foreground::NoteEditor(NoteEditor::new(None, target, String::new()));
            }
            Err(rejection) => self.app.chrome.message = Some(rejection.message().into()),
        }
        true
    }

    pub(in crate::app) fn edit_note_externally(&mut self) -> bool {
        if self.editor_command().is_none() {
            return true;
        }
        if self.choose_note(NoteAction::External) {
            return true;
        }
        if !self.open_note() {
            return false;
        }
        self.run_note_external_editor();
        true
    }
}
