use crate::repository::{DiffLinePosition, DiffLineType};

mod update;
mod view;

pub(super) use update::syntax_job;
pub(super) use view::{diff_line, prepare_emphasis, syntax_style};

#[derive(Clone, Copy)]
pub(super) enum DiffRow {
    Header(u64),
    Line(DiffLinePosition, DiffLineType),
}
