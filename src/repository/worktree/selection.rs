//! What a Status request names: a diff, a bulk scope, or part of a shown diff.
use std::borrow::Cow;

use grit_lib::{diff::structured::StructuredLine, repo_relpath::storage_bytes};

use crate::repository::DiffLinePosition;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DiffKey {
    pub(crate) path: String,
    pub(crate) staged: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StatusDiffRequest {
    pub(crate) generation: u64,
    pub(crate) revision: u64,
    pub(crate) key: DiffKey,
}

/// Bulk stage and unstage select paths from the current Status snapshot, not pathspecs.
#[derive(Clone, Debug)]
pub(crate) enum PathScope {
    All,
    /// A stored repo-relative directory; only strict file descendants are in scope.
    Directory(String),
}

impl PathScope {
    pub(in crate::repository) fn label(&self) -> &str {
        match self {
            Self::All => "all Status paths",
            Self::Directory(path) => path,
        }
    }

    /// The stored bytes of a directory scope; `None` for every Status path.
    pub(in crate::repository) fn directory(&self) -> Option<Cow<'_, [u8]>> {
        match self {
            Self::All => None,
            Self::Directory(path) => Some(storage_bytes(path)),
        }
    }
}

/// A hunk or changed line of the shown Status diff.
#[derive(Clone, Copy)]
pub(crate) enum PartialSelection {
    /// The hunk's `header_hash`.
    Hunk(u64),
    Line(DiffLinePosition),
}

impl PartialSelection {
    /// Whether a hunk line is part of the selection; a hunk selection takes every line.
    pub(in crate::repository) fn selects(self, line: &StructuredLine) -> bool {
        match self {
            Self::Hunk(_) => true,
            Self::Line(position) => {
                line.old.map(u32::try_from).transpose() == Ok(position.old_lineno)
                    && line.new.map(u32::try_from).transpose() == Ok(position.new_lineno)
            }
        }
    }
}
