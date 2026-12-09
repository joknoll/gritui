use crate::app::diff::HunkDirection;
use crate::app::keymap::TextEdit;
use crate::app::review::Target;
use crate::app::text::TextBuffer;

#[derive(Clone, Copy)]
pub(in crate::app) enum NoteAction {
    Edit,
    External,
    Delete,
}

pub(in crate::app) struct NoteEditor {
    pub(in crate::app) id: Option<u64>,
    pub(in crate::app) target: Target,
    buffer: TextBuffer,
    original: String,
    pub(in crate::app) error: Option<String>,
    pub(in crate::app) discard_confirmation: bool,
}

impl NoteEditor {
    pub(in crate::app) fn new(id: Option<u64>, target: Target, text: String) -> Self {
        Self {
            id,
            target,
            original: text.clone(),
            buffer: TextBuffer::new(text),
            error: None,
            discard_confirmation: false,
        }
    }

    pub(in crate::app) fn text(&self) -> &str {
        self.buffer.text()
    }

    pub(in crate::app) fn cursor_parts(&self) -> (&str, &str) {
        self.buffer.cursor_parts()
    }

    pub(super) fn into_parts(self) -> (String, Target) {
        (self.buffer.into_text(), self.target)
    }

    pub(super) fn dirty(&self) -> bool {
        self.buffer.text() != self.original
    }

    pub(in crate::app) fn replace_text(&mut self, text: String) {
        self.buffer = TextBuffer::new(text);
        self.error = None;
    }

    pub(super) fn insert(&mut self, text: &str) {
        self.buffer.insert(text);
        self.error = None;
    }

    #[cfg(test)]
    pub(super) fn move_to(&mut self, cursor: usize) -> bool {
        self.buffer.move_to(cursor)
    }

    pub(super) fn edit(&mut self, edit: TextEdit) {
        self.buffer.edit(edit);
        self.error = None;
    }
}

/// Review notes being written, chosen or navigated; notes themselves live in `Review`.
#[derive(Default)]
pub(in crate::app) struct NotesState {
    pub(in crate::app) pending_delete: bool,
    pub(in crate::app) pending_navigation: Option<HunkDirection>,
    pub(in crate::app) active: Option<u64>,
}

impl NotesState {
    /// Forgets selected comment and half-typed `dd`, as when preview under them changes.
    pub(in crate::app) const fn deselect(&mut self) {
        self.active = None;
        self.pending_delete = false;
    }

    /// Forgets every half-typed note chord but keeps selected comment.
    pub(in crate::app) const fn cancel_chords(&mut self) {
        self.pending_delete = false;
        self.pending_navigation = None;
    }

    /// Forgets selection and every half-typed note chord, as when view changes.
    pub(in crate::app) const fn reset(&mut self) {
        self.deselect();
        self.cancel_chords();
    }
}
