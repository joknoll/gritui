mod metrics;
mod state;
mod update;

pub(super) use metrics::prepare_emphasis;
pub(super) use state::{DiffPreview, DiffRow, DiffState, DiffTarget, LoadedDiff};
pub(super) use update::{HunkDirection, max_line_width, syntax_job};
