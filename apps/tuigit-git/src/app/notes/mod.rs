mod state;
#[cfg(test)]
mod tests;
mod update;
mod view;

pub(super) use state::{NoteChooser, NoteEditor};
pub(super) use view::{DiffProjection, RowProjection};
