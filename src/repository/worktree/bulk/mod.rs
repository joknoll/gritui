//! Stage or unstage every Status path in a scope, as the Status snapshot listed them.
mod stage;
mod unstage;

pub(super) use stage::{BulkStageTargets, normalize_directory_markers};
pub(super) use unstage::BulkUnstageTargets;
