mod state;
mod update;
mod view;

pub(super) use state::{DiffPreview, DiffRow, DiffState, DiffTarget, LoadedDiff};
pub(super) use update::{HunkDirection, max_line_width, syntax_job};
pub(super) use view::{diff_line, prepare_emphasis, syntax_style};
