//! Stage or unstage every Status path in scope, as Status snapshot listed them.
mod stage;
mod unstage;

pub(super) use stage::{BulkStageTargets, normalize_directory_markers};
pub(super) use unstage::BulkUnstageTargets;
