//! Display text for repository paths, which Grit stores as escaped strings or raw bytes.
use grit_lib::repo_relpath::display;

// Keep the stored-string encoding and the byte-path conversion behind this adapter.
pub(crate) use grit_lib::{
    index::worktree_path_from_index_rel,
    repo_relpath::{storage_bytes, storage_string, worktree_abs},
};
use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

/// The same eight-hex-digit abbreviation for both SHA-1 and SHA-256 IDs.
pub(crate) fn short_commit(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// Label for a stored path string, unescaping it when the bytes are valid UTF-8.
pub(crate) fn stored_path_label(stored: &str) -> Cow<'_, str> {
    if let Cow::Owned(bytes) = storage_bytes(stored) {
        return Cow::Owned(String::from_utf8(bytes).unwrap_or_else(|_| display(stored, true)));
    }
    Cow::Borrowed(stored)
}

/// Label for raw path bytes.
pub(crate) fn byte_path_label(path: &[u8]) -> Cow<'_, str> {
    std::str::from_utf8(path).map_or_else(
        |_| Cow::Owned(display(&storage_string(path), true)),
        Cow::Borrowed,
    )
}

/// The worktree file for a stored path, with its label.
pub(crate) fn worktree_file(root: &Path, stored: &str) -> (PathBuf, String) {
    (
        worktree_abs(root, stored),
        stored_path_label(stored).into_owned(),
    )
}
