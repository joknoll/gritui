mod state;
#[cfg(test)]
mod tests;
mod update;
pub(super) use state::{NoteAction, NoteChooser, NoteEditor, NotesState};
