//! Status and the edits it selects: the scan, worktree diffs, exact file edits, bulk scopes,
//! and partial hunk or line patches.
mod bulk;
mod diff;
mod edit;
mod patch;
mod path;
mod scan;

pub(crate) use patch::{DiscardApproval, DiscardDiffSnapshot, StageSnapshot};
pub(crate) use scan::{StatusDiff, StatusItem, StatusItemType, status_diff_snapshot};
pub(super) use scan::{StatusTargets, load_diff, status};
