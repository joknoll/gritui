//! Editable text with a cursor. [`TextBuffer`] is the multi-line core of the note and commit
//! editors; [`TextInput`] is the one-line field of every prompt and the file finder.
use crate::app::keymap::TextEdit;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Tab inserts spaces, so exported Markdown and commit messages keep their layout.
const INDENT: &str = "    ";

#[derive(Default)]
pub(in crate::app) struct TextBuffer {
    text: String,
    // Always a UTF-8 character boundary in `text`.
    cursor: usize,
}

impl TextBuffer {
    /// The text with the cursor at its end.
    pub(in crate::app) const fn new(text: String) -> Self {
        let cursor = text.len();
        Self { text, cursor }
    }

    pub(in crate::app) fn text(&self) -> &str {
        &self.text
    }

    /// The text before and after the cursor.
    pub(in crate::app) fn cursor_parts(&self) -> (&str, &str) {
        self.text.split_at(self.cursor)
    }

    pub(in crate::app) fn into_text(self) -> String {
        self.text
    }

    pub(in crate::app) fn replace(&mut self, text: String) {
        *self = Self::new(text);
    }

    pub(in crate::app) fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    /// Moves the cursor to byte `cursor` if it is a character boundary.
    pub(in crate::app) fn move_to(&mut self, cursor: usize) -> bool {
        if !self.text.is_char_boundary(cursor) {
            return false;
        }
        self.cursor = cursor;
        true
    }

    /// Applies `edit` and reports whether the text changed; cursor moves leave it unchanged.
    pub(in crate::app) fn edit(&mut self, edit: TextEdit) -> bool {
        let cursor = match edit {
            TextEdit::Insert(ch) => {
                self.insert(ch.encode_utf8(&mut [0; 4]));
                return true;
            }
            TextEdit::Newline => {
                self.insert("\n");
                return true;
            }
            TextEdit::Indent => {
                self.insert(INDENT);
                return true;
            }
            TextEdit::Backspace => return self.delete_back(self.previous_char()),
            TextEdit::DeleteWord => return self.delete_back(Some(self.word_start())),
            TextEdit::DeleteToStart => return self.delete_back(Some(self.line_start())),
            TextEdit::Delete => {
                let Some(end) = self.next_char() else {
                    return false;
                };
                self.text.replace_range(self.cursor..end, "");
                return true;
            }
            TextEdit::Left => self.previous_char(),
            TextEdit::Right => self.next_char(),
            TextEdit::Home => Some(self.line_start()),
            TextEdit::End => Some(self.line_end()),
            TextEdit::Up => self.vertical_position(false),
            TextEdit::Down => self.vertical_position(true),
        };
        if let Some(cursor) = cursor {
            self.move_to(cursor);
        }
        false
    }

    /// Deletes from `start` to the cursor.
    fn delete_back(&mut self, start: Option<usize>) -> bool {
        let Some(start) = start.filter(|&start| start < self.cursor) else {
            return false;
        };
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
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
        Some(self.cursor + ch.len_utf8())
    }

    /// The start of the word before the cursor, skipping the spaces that end it first.
    fn word_start(&self) -> usize {
        let before = self.cursor_parts().0;
        let trimmed = before.trim_end();
        trimmed
            .char_indices()
            .rev()
            .take_while(|(_, ch)| !ch.is_whitespace())
            .last()
            .map_or(trimmed.len(), |(index, _)| index)
    }

    fn line_start(&self) -> usize {
        self.cursor - last_line(self.cursor_parts().0).len()
    }

    fn line_end(&self) -> usize {
        self.cursor + first_line(self.cursor_parts().1).len()
    }

    fn vertical_position(&self, down: bool) -> Option<usize> {
        let (before, after) = self.cursor_parts();
        let column = last_line(before).width();
        let (start, line) = if down {
            let (_, next) = after.split_once('\n')?;
            (self.text.len() - next.len(), first_line(next))
        } else {
            let (previous, _) = before.rsplit_once('\n')?;
            let line = last_line(previous);
            (previous.len() - line.len(), line)
        };
        Some(start + column_offset(line, column))
    }
}

impl From<String> for TextBuffer {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

impl From<&str> for TextBuffer {
    fn from(text: &str) -> Self {
        Self::new(text.to_owned())
    }
}

/// A one-line field: newlines and tabs become spaces, and control characters are dropped.
#[derive(Default)]
pub(in crate::app) struct TextInput(TextBuffer);

impl TextInput {
    pub(in crate::app) fn new(text: &str) -> Self {
        Self(TextBuffer::new(one_line(text)))
    }

    pub(in crate::app) fn text(&self) -> &str {
        self.0.text()
    }

    pub(in crate::app) fn cursor_parts(&self) -> (&str, &str) {
        self.0.cursor_parts()
    }

    /// Applies `edit` and reports whether the text changed. Line breaks and vertical moves
    /// have no meaning in one line and are ignored.
    pub(in crate::app) fn edit(&mut self, edit: TextEdit) -> bool {
        match edit {
            TextEdit::Insert(ch) if ch.is_control() => false,
            TextEdit::Newline | TextEdit::Indent | TextEdit::Up | TextEdit::Down => false,
            TextEdit::Insert(_)
            | TextEdit::Left
            | TextEdit::Right
            | TextEdit::Home
            | TextEdit::End
            | TextEdit::Backspace
            | TextEdit::Delete
            | TextEdit::DeleteWord
            | TextEdit::DeleteToStart => self.0.edit(edit),
        }
    }

    pub(in crate::app) fn paste(&mut self, text: &str) {
        self.0.insert(&one_line(text));
    }
}

fn one_line(text: &str) -> String {
    text.chars()
        .filter_map(|ch| match ch {
            '\n' | '\r' | '\t' => Some(' '),
            ch if ch.is_control() => None,
            ch => Some(ch),
        })
        .collect()
}

fn first_line(text: &str) -> &str {
    text.split('\n').next().unwrap_or_default()
}

fn last_line(text: &str) -> &str {
    text.rsplit('\n').next().unwrap_or_default()
}

/// The byte offset in `line` at display column `columns`.
fn column_offset(line: &str, mut columns: usize) -> usize {
    for (index, ch) in line.char_indices() {
        let Some(remaining) = columns.checked_sub(ch.width().unwrap_or(0)) else {
            return index;
        };
        columns = remaining;
    }
    line.len()
}

#[cfg(test)]
mod tests {
    use super::{TextBuffer, TextInput};
    use crate::app::keymap::TextEdit;

    fn typed(text: &str) -> TextInput {
        let mut input = TextInput::default();
        for ch in text.chars() {
            input.edit(TextEdit::Insert(ch));
        }
        input
    }

    #[test]
    fn a_line_edits_at_its_cursor() {
        let mut input = typed("fix bug");
        input.edit(TextEdit::Home);
        input.edit(TextEdit::Delete);
        input.edit(TextEdit::Insert('F'));
        input.edit(TextEdit::End);
        input.edit(TextEdit::Left);
        input.edit(TextEdit::Left);
        input.edit(TextEdit::Left);
        input.edit(TextEdit::Insert('a'));
        assert_eq!(input.text(), "Fix abug");
        assert_eq!(input.cursor_parts(), ("Fix a", "bug"));
    }

    #[test]
    fn word_and_line_deletes_stop_at_the_cursor() {
        let mut input = typed("one two  three");
        input.edit(TextEdit::Left);
        assert!(input.edit(TextEdit::DeleteWord));
        assert_eq!(input.cursor_parts(), ("one two  ", "e"));
        assert!(input.edit(TextEdit::DeleteWord));
        assert_eq!(input.cursor_parts(), ("one ", "e"));
        assert!(input.edit(TextEdit::DeleteToStart));
        assert_eq!(input.text(), "e");
        assert!(!input.edit(TextEdit::Backspace));
    }

    #[test]
    fn a_line_takes_pasted_lines_as_spaces_and_ignores_line_edits() {
        let mut input = TextInput::new("a\tb");
        input.paste("c\r\nd\u{7}");
        assert!(!input.edit(TextEdit::Newline));
        assert!(!input.edit(TextEdit::Insert('\u{1b}')));
        assert_eq!(input.text(), "a bc  d");
    }

    #[test]
    fn vertical_moves_keep_the_display_column() {
        let mut buffer = TextBuffer::new("表x\nabcd".to_owned());
        buffer.edit(TextEdit::Up);
        assert_eq!(buffer.cursor_parts().0, "表x");
        buffer.edit(TextEdit::Left);
        buffer.edit(TextEdit::Down);
        assert_eq!(buffer.cursor_parts(), ("表x\nab", "cd"));
    }
}
