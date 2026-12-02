mod card;
mod state;
#[cfg(test)]
mod tests;
mod update;
mod view;

pub(super) use card::{note_editor_cursor_row, note_editor_lines, note_lines};
pub(super) use state::{NoteChooser, NoteEditor};
pub(super) use view::{DiffProjection, RowProjection};
