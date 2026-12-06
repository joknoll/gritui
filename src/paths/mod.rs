//! Repository paths as the UI shows them: display labels and the byte-path tree used by
//! Status, Files and commit detail. Paths stay in Grit's stored encodings.
mod tree;

pub(crate) use crate::repository::path::{byte_path_label, stored_path_label, worktree_file};
pub(crate) use tree::{Expansion, MoveSelection, RowKind, Tree};
