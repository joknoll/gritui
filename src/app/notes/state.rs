use crate::app::diff::HunkDirection;
use crate::app::keymap::TextEdit;
use crate::app::review::Target;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Tab in a note inserts spaces, so the exported Markdown keeps its layout.
const INDENT: &str = "    ";

#[derive(Clone, Copy)]
pub(in crate::app) enum NoteAction {
    Edit,
    External,
    Delete,
}

pub(in crate::app) struct NoteChooser {
    pub(in crate::app) ids: Vec<u64>,
    pub(in crate::app) selected: usize,
    pub(in crate::app) action: NoteAction,
}

pub(in crate::app) struct NoteEditor {
    pub(in crate::app) id: Option<u64>,
    pub(in crate::app) target: Target,
    text: String,
    // Always a UTF-8 character boundary in `text`.
    cursor: usize,
    original: String,
    pub(in crate::app) error: Option<String>,
    pub(in crate::app) discard_confirmation: bool,
}

impl NoteEditor {
    pub(in crate::app) fn new(id: Option<u64>, target: Target, text: String) -> Self {
        Self {
            id,
            target,
            cursor: text.len(),
            original: text.clone(),
            text,
            error: None,
            discard_confirmation: false,
        }
    }

    pub(in crate::app) fn text(&self) -> &str {
        &self.text
    }

    pub(in crate::app) fn cursor_parts(&self) -> (&str, &str) {
        self.text.split_at(self.cursor)
    }

    pub(super) fn into_parts(self) -> (String, Target) {
        (self.text, self.target)
    }

    pub(super) fn dirty(&self) -> bool {
        self.text != self.original
    }

    pub(in crate::app) fn replace_text(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
        self.error = None;
    }

    pub(super) fn insert(&mut self, text: &str) {
        if let Some(cursor) = self.cursor.checked_add(text.len()) {
            self.text.insert_str(self.cursor, text);
            self.cursor = cursor;
            self.error = None;
        }
    }

    pub(super) fn move_to(&mut self, cursor: usize) -> bool {
        if !self.text.is_char_boundary(cursor) {
            return false;
        }
        self.cursor = cursor;
        true
    }

    fn previous_char(&self) -> Option<usize> {
        self.cursor_parts()
            .0
            .char_indices()
            .next_back()
            .map(|(index, _)| index)
    }

    fn next_char(&self) -> Option<usize> {
        let ch = self.cursor_parts().1.chars().next()?;
        self.cursor.checked_add(ch.len_utf8())
    }

    fn line_start(&self) -> Option<usize> {
        self.cursor
            .checked_sub(last_line(self.cursor_parts().0).len())
    }

    fn line_end(&self) -> Option<usize> {
        self.cursor
            .checked_add(first_line(self.cursor_parts().1).len())
    }

    fn vertical_position(&self, down: bool) -> Option<usize> {
        let (before, after) = self.cursor_parts();
        let column = last_line(before).width();
        let (start, line) = if down {
            let (_, next) = after.split_once('\n')?;
            (self.text.len().checked_sub(next.len())?, first_line(next))
        } else {
            let (previous, _) = before.rsplit_once('\n')?;
            let line = last_line(previous);
            (previous.len().checked_sub(line.len())?, line)
        };
        start.checked_add(column_offset(line, column))
    }

    pub(super) fn edit(&mut self, edit: TextEdit) {
        let cursor = match edit {
            TextEdit::Insert(ch) => {
                self.insert(ch.encode_utf8(&mut [0; 4]));
                return;
            }
            TextEdit::Newline => {
                self.insert("\n");
                return;
            }
            TextEdit::Indent => {
                self.insert(INDENT);
                return;
            }
            TextEdit::Left => self.previous_char(),
            TextEdit::Right => self.next_char(),
            TextEdit::Home => self.line_start(),
            TextEdit::End => self.line_end(),
            TextEdit::Up => self.vertical_position(false),
            TextEdit::Down => self.vertical_position(true),
            TextEdit::Backspace => {
                if let Some(start) = self.previous_char() {
                    self.text.replace_range(start..self.cursor, "");
                    self.cursor = start;
                }
                None
            }
            TextEdit::Delete => {
                if let Some(end) = self.next_char() {
                    self.text.replace_range(self.cursor..end, "");
                }
                None
            }
        };
        if let Some(cursor) = cursor {
            self.move_to(cursor);
        }
        self.error = None;
    }
}

fn first_line(text: &str) -> &str {
    text.split('\n').next().unwrap_or_default()
}

fn last_line(text: &str) -> &str {
    text.rsplit('\n').next().unwrap_or_default()
}

fn column_offset(line: &str, mut columns: usize) -> usize {
    for (index, ch) in line.char_indices() {
        let Some(remaining) = columns.checked_sub(ch.width().unwrap_or(0)) else {
            return index;
        };
        columns = remaining;
    }
    line.len()
}

/// Review notes being written, chosen or navigated; the notes themselves live in `Review`.
#[derive(Default)]
pub(in crate::app) struct NotesState {
    pub(in crate::app) pending_delete: bool,
    pub(in crate::app) pending_navigation: Option<HunkDirection>,
    pub(in crate::app) active: Option<u64>,
}
