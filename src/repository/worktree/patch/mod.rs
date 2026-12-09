//! Partial edits of one file: stage, unstage or discard hunk or line of shown diff,
//! checked against snapshot it was shown with.
pub(super) mod discard;
pub(super) mod stage;
pub(super) mod unstage;

pub(crate) use discard::{DiscardApproval, DiscardDiffSnapshot};
pub(crate) use stage::StageSnapshot;
