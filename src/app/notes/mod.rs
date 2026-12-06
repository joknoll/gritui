mod card;
mod state;
#[cfg(test)]
mod tests;
mod update;
mod view;

pub(super) use card::note_lines;
pub(super) use state::{NoteChooser, NoteEditor, NotesState};
pub(super) use view::{DiffProjection, RowProjection};
