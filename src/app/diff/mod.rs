mod state;
mod update;
mod view;

pub(super) use state::{DiffRow, DiffState};
pub(super) use update::{HunkDirection, syntax_job};
pub(super) use view::{diff_line, prepare_emphasis, syntax_style};
