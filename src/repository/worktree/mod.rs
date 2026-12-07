//! Status and the edits it selects: the scan, worktree diffs, exact file edits, bulk scopes,
//! and partial hunk or line patches.
mod bulk;
mod diff;
mod edit;
mod index;
mod patch;
mod path;
mod scan;
mod selection;
#[cfg(test)]
mod tracking_tests;

pub(crate) use diff::status_diff_snapshot;
pub(crate) use edit::{EditAction, FileEdit};
pub(crate) use patch::{DiscardApproval, DiscardDiffSnapshot, StageSnapshot};
#[cfg(test)]
pub(super) use scan::status;
pub(super) use scan::{Divergence, StatusRows, StatusTargets, load_diff, scan_status};
pub(crate) use scan::{StatusDiff, StatusItem, StatusItemType};
pub(crate) use selection::{DiffKey, PartialSelection, PathScope, StatusDiffRequest};
