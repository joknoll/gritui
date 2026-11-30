use std::path::Path;

use asyncgit::sync::{RepoPath, diff as legacy_diff};

use super::{DiffLine, DiffLinePosition, DiffLineType, FileDiff, Hunk};
#[cfg(not(feature = "grit-read"))]
use super::{StatusItem, StatusItemType};

pub(super) fn repo_path(path: &Path) -> RepoPath {
    // Do not rediscover or canonicalize: asyncgit opens this same start path itself.
    RepoPath::Path(path.to_path_buf())
}

impl From<legacy_diff::FileDiff> for FileDiff {
    fn from(diff: legacy_diff::FileDiff) -> Self {
        Self {
            hunks: diff
                .hunks
                .into_iter()
                .map(|hunk| Hunk {
                    header_hash: hunk.header_hash,
                    lines: hunk
                        .lines
                        .into_iter()
                        .map(|line| DiffLine {
                            content: line.content,
                            line_type: match line.line_type {
                                legacy_diff::DiffLineType::None => DiffLineType::None,
                                legacy_diff::DiffLineType::Header => DiffLineType::Header,
                                legacy_diff::DiffLineType::Add => DiffLineType::Add,
                                legacy_diff::DiffLineType::Delete => DiffLineType::Delete,
                            },
                            position: DiffLinePosition {
                                old_lineno: line.position.old_lineno,
                                new_lineno: line.position.new_lineno,
                            },
                        })
                        .collect(),
                })
                .collect(),
            lines: diff.lines,
            untracked: diff.untracked,
            sizes: diff.sizes,
            size_delta: diff.size_delta,
        }
    }
}

impl From<DiffLinePosition> for legacy_diff::DiffLinePosition {
    fn from(position: DiffLinePosition) -> Self {
        Self {
            old_lineno: position.old_lineno,
            new_lineno: position.new_lineno,
        }
    }
}

#[cfg(not(feature = "grit-read"))]
impl From<asyncgit::StatusItem> for StatusItem {
    fn from(item: asyncgit::StatusItem) -> Self {
        Self {
            path: item.path,
            status: match item.status {
                asyncgit::StatusItemType::New => StatusItemType::New,
                asyncgit::StatusItemType::Modified => StatusItemType::Modified,
                asyncgit::StatusItemType::Deleted => StatusItemType::Deleted,
                asyncgit::StatusItemType::Renamed => StatusItemType::Renamed,
                asyncgit::StatusItemType::Typechange => StatusItemType::Typechange,
                asyncgit::StatusItemType::Conflicted => StatusItemType::Conflicted,
            },
        }
    }
}
