//! Status and the edits it selects: the scan, worktree diffs, exact file edits, bulk scopes,
//! and partial hunk or line patches.
mod bulk;
mod diff;
mod edit;
mod patch;
mod path;
mod scan;
mod selection;

pub(crate) use edit::{EditAction, FileEdit};
pub(crate) use patch::{DiscardApproval, DiscardDiffSnapshot, StageSnapshot};
pub(crate) use scan::{StatusDiff, StatusItem, StatusItemType, status_diff_snapshot};
pub(super) use scan::{StatusRows, StatusTargets, load_diff, status};
pub(crate) use selection::{DiffKey, PartialSelection, PathScope};
