use super::state::{NoteAction, NoteChooser};
use crate::app::keymap;
use crate::app::keymap::ConfirmKey;
use crate::app::keymap::MenuKey;
use crate::app::keymap::NoteEditorKey;
use crate::app::keymap::NoteJump;
use crate::app::keymap::NoteKey;
use crate::app::review;
use crate::app::{
    App, View,
    diff::HunkDirection,
    history::HistoryFocus,
    notes::NoteEditor,
    review::{Side, Target, source_line},
    status::Focus,
};
use crate::error_summary::error_summary;
use crate::repository::DiffLineType;
use crate::repository::tracked_file::{Content, Mode};
use crossterm::event::KeyEvent;

impl App {
    pub(in crate::app) fn paste_note(&mut self, text: &str) -> bool {
        let Some(editor) = &mut self.notes.editor else {
            return false;
        };
        if editor.discard_confirmation {
            return false;
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = text
            .chars()
            .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
            .collect::<String>();
        editor.insert(&text);
        true
    }

    pub(in crate::app) fn handle_note_shortcut(&mut self, key: KeyEvent) -> Option<bool> {
        let note_context = match self.view {
            View::Status => true,
            View::History => {
                self.history.detail
                    && !self.history.branches_open
                    && self.history.focus == HistoryFocus::Diff
            }
            View::Files => {
                self.files.request.mode == Mode::Source
                    || self.files.request.mode == Mode::History && self.files.source_focus
            }
        };
        let delete = std::mem::take(&mut self.notes.pending_delete);
        if delete && self.chrome.message.as_deref() == Some("d again to delete comment") {
            self.chrome.message = None;
        }
        let direction = self.notes.pending_navigation.take();
        if !note_context {
            self.notes.active = None;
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
                Some(NoteJump::Paragraph) => self.navigate_paragraph(direction),
                None => true,
            });
        }
        let action = keymap::note(key);
        if let Some(NoteKey::Delete) = action {
            if delete {
                return Some(self.choose_note(NoteAction::Delete));
            }
            self.notes.pending_delete = true;
            self.chrome.message = Some("d again to delete comment".into());
            return Some(true);
        }
        let content_focus = self.view == View::Status && self.status.focus == Focus::Diff
            || self.view == View::History
            || self.view == View::Files && self.files.source_focus;
        if let Some(NoteKey::Navigate(direction)) = action
            && content_focus
        {
            self.notes.pending_navigation = Some(direction);
            return Some(true);
        }
        if !matches!(action, Some(NoteKey::Edit)) {
            self.notes.active = None;
        }
        None
    }

    fn note_matches_location(&self, note: &review::Note) -> bool {
        if self.view == View::Files {
            if self.files.request.mode == Mode::Source {
                return matches!(&note.target, Target::Source { path, range }
                    if Some(path) == self.files.path.as_ref() && range.is_none_or(|(start, end)|
                        self.files.source_focus && (source_line(self.files.selected)) >= start && (source_line(self.files.selected)) <= end));
            }
            if self.files.request.mode != Mode::History || !self.files.source_focus {
                return false;
            }
        }
        let Some(current_path) = self.review_diff_path() else {
            return false;
        };
        match &note.target {
            Target::Source { .. } => false,
            Target::File { path } => path == &current_path,
            Target::Hunk { path, header } => {
                path == &current_path
                    && self.selected_review_line().is_some_and(|(_, index)| {
                        self.review_diff()
                            .is_some_and(|diff| diff.hunks[index].header_hash == *header)
                    })
            }
            Target::Lines {
                path,
                side,
                start,
                end,
            } => {
                path == &current_path
                    && self.selected_review_line().is_some_and(|(line, _)| {
                        let line_side = if line.line_type == DiffLineType::Delete {
                            Side::Old
                        } else {
                            Side::New
                        };
                        let number = if *side == Side::Old {
                            line.position.old_lineno
                        } else {
                            line.position.new_lineno
                        };
                        *side == line_side
                            && number.is_some_and(|number| number >= *start && number <= *end)
                    })
            }
        }
    }

    pub(in crate::app) fn matching_note_ids(&self) -> Vec<u64> {
        let mut ids = self
            .review
            .draft
            .notes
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

    pub(in crate::app) fn choose_note(&mut self, action: NoteAction) -> bool {
        let ids = self.matching_note_ids();
        if ids.is_empty() {
            return false;
        }
        if let Some(id) = self
            .notes
            .active
            .filter(|id| ids.contains(id))
            .or_else(|| (ids.len() == 1).then(|| ids[0]))
        {
            return self.apply_note_action(id, action);
        }
        self.notes.chooser = Some(NoteChooser {
            ids,
            selected: 0,
            action,
        });
        true
    }

    fn apply_note_action(&mut self, id: u64, action: NoteAction) -> bool {
        if matches!(action, NoteAction::Delete) {
            self.review.delete(id);
            self.notes.active = None;
            self.chrome.message = Some("Comment deleted · u undo".into());
            return true;
        }
        let Some(note) = self.review.draft.notes.iter().find(|note| note.id == id) else {
            return false;
        };
        self.notes.editor = Some(NoteEditor::new(
            Some(id),
            note.target.clone(),
            note.anchor.clone(),
            note.text.clone(),
        ));
        if let Some((index, _)) = self
            .note_positions()
            .into_iter()
            .find(|(_, note)| *note == id)
        {
            if self.view == View::Files {
                self.files.selected = index;
            } else {
                self.diff.selected = index;
            }
        }
        if matches!(action, NoteAction::External) {
            self.run_note_external_editor();
        }
        true
    }

    pub(in crate::app) fn run_note_external_editor(&mut self) {
        let Some(command) = self.settings.editor.clone() else {
            self.chrome.message =
                Some("no editor configured; set editor, $VISUAL, or $EDITOR".into());
            return;
        };
        let Some(editor) = &self.notes.editor else {
            return;
        };
        self.context.effects.push(crate::app::Effect::EditText {
            command,
            text: editor.text.clone(),
            target: crate::app::update::EditTarget::Note,
        });
    }

    pub(in crate::app) fn handle_note_chooser_key(&mut self, key: KeyEvent) -> bool {
        let Some(chooser) = self.notes.chooser.as_mut() else {
            return false;
        };
        match keymap::menu(key) {
            Some(MenuKey::Close) => self.notes.chooser = None,
            Some(MenuKey::Up) => {
                chooser.selected = chooser.selected.saturating_sub(1);
            }
            Some(MenuKey::Down) => {
                chooser.selected = (chooser.selected + 1).min(chooser.ids.len().saturating_sub(1));
            }
            Some(MenuKey::Choose) => {
                let Some(id) = chooser.ids.get(chooser.selected).copied() else {
                    return false;
                };
                let action = chooser.action;
                self.notes.chooser = None;
                return self.apply_note_action(id, action);
            }
            None => return false,
        }
        true
    }

    pub(in crate::app) fn note_positions(&self) -> Vec<(usize, u64)> {
        if self.view == View::Files && self.files.request.mode == Mode::Source {
            return self
                .review
                .draft
                .notes
                .iter()
                .filter_map(|note| match &note.target {
                    Target::Source { path, range } if Some(path) == self.files.path.as_ref() => {
                        Some((
                            range
                                .map_or(0, |(_, end)| end.saturating_sub(1) as usize)
                                .min(self.files.len().saturating_sub(1)),
                            note.id,
                        ))
                    }
                    _ => None,
                })
                .collect();
        }
        let (path, diff) = if self.view == View::Files {
            let Content::History(entries) = &self.files.content else {
                return Vec::new();
            };
            let Some(entry) = entries.get(self.files.history_selected) else {
                return Vec::new();
            };
            let Some(path) = &self.files.path else {
                return Vec::new();
            };
            (
                format!("{}:{path}", entry.id),
                self.files.history_diff.as_ref(),
            )
        } else {
            let Some(key) = &self.diff.key else {
                return Vec::new();
            };
            (key.path.clone(), self.diff.file.as_ref())
        };
        let Some(diff) = diff else {
            return self
                .review
                .draft
                .notes
                .iter()
                .filter_map(|note| match &note.target {
                    Target::File { path: target }
                    | Target::Hunk { path: target, .. }
                    | Target::Lines { path: target, .. }
                        if target == &path =>
                    {
                        Some((0, note.id))
                    }
                    _ => None,
                })
                .collect();
        };
        self.review
            .draft
            .notes
            .iter()
            .filter_map(|note| {
                let mut index = 0;
                for hunk in &diff.hunks {
                    for line in &hunk.lines {
                        let matches = match &note.target {
                            Target::File { path: target } => target == &path,
                            Target::Hunk {
                                path: target,
                                header,
                            } => target == &path && *header == hunk.header_hash,
                            Target::Lines {
                                path: target,
                                side,
                                end,
                                ..
                            } => {
                                let line_side = if line.line_type == DiffLineType::Delete {
                                    Side::Old
                                } else {
                                    Side::New
                                };
                                target == &path
                                    && *side == line_side
                                    && (if *side == Side::Old {
                                        line.position.old_lineno
                                    } else {
                                        line.position.new_lineno
                                    }) == Some(*end)
                            }
                            Target::Source { .. } => false,
                        };
                        if matches {
                            return Some((index, note.id));
                        }
                        index += 1;
                    }
                }
                match &note.target {
                    Target::File { path: target }
                    | Target::Hunk { path: target, .. }
                    | Target::Lines { path: target, .. }
                        if target == &path =>
                    {
                        Some((0, note.id))
                    }
                    _ => None,
                }
            })
            .collect()
    }

    fn navigate_note(&mut self, direction: HunkDirection) -> bool {
        let mut positions = self.note_positions();
        positions.sort_unstable();
        let selected = if self.view == View::Files {
            self.files.selected
        } else {
            self.diff.selected
        };
        let target = if let Some(active) = self
            .notes
            .active
            .and_then(|id| positions.iter().position(|(_, note)| *note == id))
        {
            match direction {
                HunkDirection::Next => positions.get(active + 1),
                HunkDirection::Previous => {
                    active.checked_sub(1).and_then(|index| positions.get(index))
                }
            }
        } else {
            match direction {
                HunkDirection::Next => positions.iter().find(|(index, _)| *index >= selected),
                HunkDirection::Previous => {
                    positions.iter().rev().find(|(index, _)| *index <= selected)
                }
            }
        };
        let Some(&(index, id)) = target else {
            self.chrome.message = Some("No more comments in this file".into());
            return true;
        };
        if self.view == View::Files {
            self.files.selected = index;
        } else {
            self.diff.selected = index;
        }
        self.notes.active = Some(id);
        self.chrome.message = Some("Comment selected · e edit · E editor · dd delete".into());
        true
    }

    fn navigate_note_hunk(&mut self, direction: HunkDirection) -> bool {
        if self.view != View::Files {
            return self.move_to_hunk(direction);
        }
        if self.files.request.mode != Mode::History {
            return false;
        }
        let Some(diff) = &self.files.history_diff else {
            return false;
        };
        let mut offset = 0;
        let starts = diff
            .hunks
            .iter()
            .map(|hunk| {
                let start = offset;
                offset += hunk.lines.len();
                start
            })
            .collect::<Vec<_>>();
        let next = match direction {
            HunkDirection::Next => starts
                .into_iter()
                .find(|index| *index > self.files.selected),
            HunkDirection::Previous => starts
                .into_iter()
                .rev()
                .find(|index| *index < self.files.selected),
        };
        if let Some(index) = next {
            self.files.selected = index;
            return true;
        }
        false
    }
}

impl App {
    pub(in crate::app) fn handle_note_editor_key(&mut self, key: KeyEvent) -> bool {
        let Some(editor) = self.notes.editor.as_mut() else {
            return false;
        };
        if editor.discard_confirmation {
            match keymap::confirm(key) {
                Some(ConfirmKey::Accept) => self.notes.editor = None,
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
                    self.notes.editor = None;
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
        let Some(mut editor) = self.notes.editor.take() else {
            return false;
        };
        if editor.text.trim().is_empty() {
            editor.error = Some("Comment cannot be blank".into());
            self.notes.editor = Some(editor);
            return true;
        }
        let result = match editor.id {
            Some(id) => self.review.edit(id, editor.text),
            None => self.review.add(editor.text, editor.target, editor.anchor),
        };
        self.chrome.message = Some(result.err().map_or_else(
            || "Comment saved · y copy review".into(),
            |error| error_summary(&error),
        ));
        true
    }

    pub(in crate::app) fn open_file_note(&mut self) -> bool {
        let Some(path) = self.review_diff_path() else {
            return false;
        };
        self.notes.editor = Some(NoteEditor::new(
            None,
            Target::File { path },
            None,
            String::new(),
        ));
        true
    }

    pub(in crate::app) fn open_note(&mut self, hunk: bool) -> bool {
        if self.view == View::Files
            && self.files.request.mode != crate::repository::tracked_file::Mode::History
        {
            return !hunk && self.open_source_note(false);
        }
        let Some(path) = self.review_diff_path() else {
            return false;
        };
        let Some(diff) = self.review_diff() else {
            return false;
        };
        let (selected, visual) = if self.view == View::Files {
            (self.files.selected, self.files.visual)
        } else {
            (self.diff.selected, self.diff.visual_anchor)
        };
        match review::diff_note(diff, path, selected, visual, self.refresh.generation, hunk) {
            Ok((target, anchor)) => {
                self.diff.visual_anchor = None;
                self.files.visual = None;
                self.notes.editor = Some(NoteEditor::new(None, target, anchor, String::new()));
            }
            Err(rejection) => self.chrome.message = Some(rejection.message().into()),
        }
        true
    }

    pub(in crate::app) fn edit_selected_note(&mut self) -> bool {
        self.choose_note(NoteAction::Edit)
    }

    pub(in crate::app) fn edit_note_externally(&mut self) -> bool {
        if self.settings.editor.is_none() {
            self.chrome.message =
                Some("no editor configured; set editor, $VISUAL, or $EDITOR".into());
            return true;
        }
        if self.choose_note(NoteAction::External) {
            return true;
        }
        if !self.open_note(false) {
            return false;
        }
        self.run_note_external_editor();
        true
    }
}
