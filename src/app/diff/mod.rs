mod metrics;
mod state;
mod update;

pub(super) use metrics::prepare_emphasis;
pub(super) use state::{DiffPreview, DiffRow, DiffState, DiffTarget, LoadedDiff};
pub(super) use update::{
    HunkDirection, PAGE_ROWS, max_line_width, move_viewport, syntax_job, tree_move,
};
