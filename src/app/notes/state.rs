use crate::app::review::{Anchor, Target};
use crate::app::{diff::HunkDirection, review::Prefix};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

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
    pub(in crate::app) anchor: Option<Anchor>,
    pub(in crate::app) text: String,
    pub(in crate::app) cursor: usize,
    pub(in crate::app) original: String,
    pub(in crate::app) error: Option<String>,
    pub(in crate::app) discard_confirmation: bool,
}

impl NoteEditor {
    pub(in crate::app) fn new(
        id: Option<u64>,
        target: Target,
        anchor: Option<Anchor>,
        text: String,
    ) -> Self {
        Self {
            id,
            target,
            anchor,
            cursor: text.len(),
            original: text.clone(),
            text,
            error: None,
            discard_confirmation: false,
        }
    }

    pub(in crate::app) fn dirty(&self) -> bool {
        self.text != self.original
    }

    pub(in crate::app) fn insert(&mut self, text: &str) {
        self.cursor = self.cursor.min(self.text.len());
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
        self.error = None;
    }

    fn line_start(&self) -> usize {
        self.text[..self.cursor]
            .rfind('\n')
            .map_or(0, |index| index + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |index| self.cursor + index)
    }

    fn move_vertical(&mut self, down: bool) {
        let start = self.line_start();
        let column = self.text[start..self.cursor].width();
        let range = if down {
            let end = self.line_end();
            if end == self.text.len() {
                return;
            }
            let next = end + 1;
            next..self.text[next..]
                .find('\n')
                .map_or(self.text.len(), |offset| next + offset)
        } else {
            if start == 0 {
                return;
            }
            let end = start - 1;
            self.text[..end].rfind('\n').map_or(0, |index| index + 1)..end
        };
        let mut width = 0;
        self.cursor = range.start;
        for (index, ch) in self.text[range.clone()].char_indices() {
            let next_width = width + ch.width().unwrap_or(0);
            if next_width > column {
                break;
            }
            width = next_width;
            self.cursor = range.start + index + ch.len_utf8();
        }
    }

    pub(in crate::app) fn input(&mut self, key: KeyEvent) -> bool {
        self.cursor = self.cursor.min(self.text.len());
        match key.code {
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.insert(&ch.to_string());
            }
            KeyCode::Enter => self.insert("\n"),
            KeyCode::Tab => self.insert("    "),
            KeyCode::Left => {
                self.cursor = self.text[..self.cursor]
                    .char_indices()
                    .next_back()
                    .map_or(0, |(index, _)| index);
            }
            KeyCode::Right => {
                self.cursor += self.text[self.cursor..]
                    .chars()
                    .next()
                    .map_or(0, char::len_utf8);
            }
            KeyCode::Home => self.cursor = self.line_start(),
            KeyCode::End => self.cursor = self.line_end(),
            KeyCode::Up => self.move_vertical(false),
            KeyCode::Down => self.move_vertical(true),
            KeyCode::Backspace => {
                if let Some((start, _)) = self.text[..self.cursor].char_indices().next_back() {
                    self.text.replace_range(start..self.cursor, "");
                    self.cursor = start;
                }
            }
            KeyCode::Delete => {
                if let Some(ch) = self.text[self.cursor..].chars().next() {
                    self.text
                        .replace_range(self.cursor..self.cursor + ch.len_utf8(), "");
                }
            }
            _ => return false,
        }
        self.error = None;
        true
    }
}

/// Review notes being written, chosen or navigated; the notes themselves live in `Review`.
#[derive(Default)]
pub(in crate::app) struct NotesState {
    pub(in crate::app) editor: Option<NoteEditor>,
    pub(in crate::app) chooser: Option<NoteChooser>,
    pub(in crate::app) pending_delete: bool,
    pub(in crate::app) pending_navigation: Option<HunkDirection>,
    pub(in crate::app) preview_prefix: Option<Prefix>,
    pub(in crate::app) active: Option<u64>,
}
