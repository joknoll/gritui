//! Reads for the Files view. The index defines membership; content comes from the worktree.
use crate::report::error_summary;
use grit_lib::{
    index::worktree_path_from_index_rel, objects::ObjectId, repo::Repository,
    repo_relpath::storage_string,
};
use rootcause::{Report, prelude::ResultExt};
use thiserror::Error;

use crate::{
    paths::stored_path_label,
    repository::{SessionTarget, commit_subject_pretty},
};
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    io::Read,
    path::{Component, Path},
    thread,
};

const SOURCE_LIMIT_MIB: u64 = 2;
pub(super) const SOURCE_LIMIT: u64 = SOURCE_LIMIT_MIB * 1024 * 1024;
// Read one extra byte to detect growth after checking the metadata.
const SOURCE_READ_LIMIT: u64 = SOURCE_LIMIT + 1;

#[derive(Debug, Error)]
pub(crate) enum FilesError {
    #[error("{0}")]
    Operation(&'static str),
    #[error("source exceeds {SOURCE_LIMIT_MIB} MiB; file notes only")]
    TooLarge,
}

type FilesResult<T> = Result<T, Report<FilesError>>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Source,
    History,
}

#[derive(Clone, PartialEq)]
pub(crate) struct Request {
    pub(crate) revision: u64,
    pub(crate) path: Option<Vec<u8>>,
    pub(crate) mode: Mode,
}

pub(crate) struct Source {
    pub(crate) lines: Vec<String>,
    pub(crate) text: String,
    pub(crate) snapshot: u64,
}

pub(crate) struct FileCommit {
    pub(crate) id: String,
    pub(crate) author: String,
    pub(crate) subject: String,
}

pub(crate) enum Content {
    Source(Source),
    History(Vec<FileCommit>),
    Unavailable(String),
}

pub(super) struct LoadedFiles {
    pub(super) paths: Vec<Vec<u8>>,
    pub(super) path: Option<Vec<u8>>,
    pub(super) content: Content,
}

pub(crate) enum FileLoad {
    Loaded {
        request: Request,
        paths: Vec<Vec<u8>>,
        path: Option<Vec<u8>>,
        content: Content,
    },
    Failed {
        request: Request,
        error: Report<FilesError>,
    },
}

/// The runtime detects worker exit through `completions`, not the replaceable read queue.
pub(crate) struct TrackedFileWorker {
    sender: Sender<Request>,
    pending: Receiver<Request>,
    pub(crate) completions: Receiver<FileLoad>,
}

impl TrackedFileWorker {
    pub(crate) fn start(target: SessionTarget) -> Self {
        let (sender, pending) = bounded::<Request>(1);
        let requests = pending.clone();
        let (output, completions) = unbounded();
        thread::spawn(move || {
            while let Ok(request) = requests.recv() {
                let completion = match load(&target, &request) {
                    Ok(LoadedFiles {
                        paths,
                        path,
                        content,
                    }) => FileLoad::Loaded {
                        request,
                        paths,
                        path,
                        content,
                    },
                    Err(error) => FileLoad::Failed { request, error },
                };
                if output.send(completion).is_err() {
                    break;
                }
            }
        });
        Self {
            sender,
            pending,
            completions,
        }
    }

    pub(crate) fn request(&self, request: Request) {
        // Evict any pending read. Only the runtime submits requests, so the slot
        // is free even if the worker took the previous request first.
        drop(self.pending.try_recv());
        drop(self.sender.try_send(request));
    }
}

fn tracked_paths(repo: &Repository) -> FilesResult<Vec<Vec<u8>>> {
    let mut index = repo
        .index()
        .load(&grit_lib::index::IndexLoadOptions::default())
        .context(FilesError::Operation("reading tracked paths"))?;
    let mut paths: Vec<_> = index
        .entries_mut()
        .drain(..)
        .map(|entry| entry.path)
        .collect();
    paths.sort_unstable();
    paths.dedup();
    Ok(paths)
}

pub(super) fn read_source(root: &Path, path: &[u8]) -> FilesResult<Source> {
    #[cfg(not(unix))]
    std::str::from_utf8(path).context(FilesError::Operation("tracked path is not UTF-8"))?;
    let relative = worktree_path_from_index_rel(Path::new(""), path);
    if relative
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(Report::new(FilesError::Operation("invalid tracked path")));
    }
    // Do not follow tracked symlinks, including directory components, outside the worktree.
    let mut full = root.to_path_buf();
    for component in relative.components() {
        full.push(component);
        if std::fs::symlink_metadata(&full)
            .context(FilesError::Operation("reading source metadata"))
            .attach_with(|| full.display().to_string())?
            .file_type()
            .is_symlink()
        {
            return Err(Report::new(FilesError::Operation(
                "symlink content is unavailable",
            )));
        }
    }
    let file = std::fs::File::open(&full)
        .context(FilesError::Operation("opening source file"))
        .attach_with(|| full.display().to_string())?;
    let metadata = file
        .metadata()
        .context(FilesError::Operation("reading opened source metadata"))?;
    if !metadata.is_file() {
        return Err(Report::new(FilesError::Operation(
            "not a regular source file",
        )));
    }
    if metadata.len() > SOURCE_LIMIT {
        return Err(Report::new(FilesError::TooLarge));
    }
    read_source_text(file)
}

/// The same byte limit and text checks apply to worktree files and Git blobs.
fn read_source_text(input: impl Read) -> FilesResult<Source> {
    let mut bytes = Vec::new();
    let mut reader = input.take(SOURCE_READ_LIMIT);
    reader
        .read_to_end(&mut bytes)
        .context(FilesError::Operation("reading source file"))?;
    if reader.limit() == 0 {
        return Err(Report::new(FilesError::TooLarge));
    }
    if bytes.contains(&0) {
        return Err(Report::new(FilesError::Operation(
            "binary content; file notes only",
        )));
    }
    let text = String::from_utf8(bytes)
        .context(FilesError::Operation("non-UTF-8 content; file notes only"))?;
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    Ok(Source {
        lines: text.lines().map(str::to_owned).collect(),
        text,
        snapshot: hash.finish(),
    })
}

pub(crate) struct CommitSource {
    pub(crate) id: String,
    pub(crate) source: Source,
}

pub(super) fn commit_source(
    target: &SessionTarget,
    id: &str,
    path: &str,
    parent: bool,
) -> super::RepositoryResult<CommitSource> {
    use super::{RepositoryError::Operation, error::fail, path::storage_bytes};
    use grit_lib::objects::{FileMode, ObjectKind};
    let path = storage_bytes(path);
    if path
        .split(|&b| b == b'/')
        .any(|p| p.is_empty() || p == b"." || p == b".." || p.contains(&0))
    {
        return Err(fail("invalid source path"));
    }
    let repo = target
        .open()
        .context(Operation("opening source repository"))?;
    let mut id = id
        .parse::<ObjectId>()
        .context(Operation("reading source commit id"))?;
    let mut commit = repo
        .objects()
        .read_commit(&id)
        .context(Operation("reading source commit"))?;
    if parent {
        id = *commit
            .parents
            .first()
            .ok_or_else(|| fail("commit has no parent"))?;
        commit = repo
            .objects()
            .read_commit(&id)
            .context(Operation("reading parent commit"))?;
    }
    let entry = repo
        .odb()
        .tree_entry_at_path(&commit.tree, &path)
        .context(Operation("reading source tree"))?
        .ok_or_else(|| fail("file not found at this revision"))?;
    if !matches!(entry.mode, FileMode::REGULAR | FileMode::EXECUTABLE) {
        return Err(fail("not a regular source file"));
    }
    let info = repo
        .odb()
        .read_info(&entry.oid)
        .context(Operation("reading blob header"))?;
    if info.kind != ObjectKind::Blob {
        return Err(fail("source is not a blob"));
    }
    if info.size > SOURCE_LIMIT {
        return Err(fail("source exceeds 2 MiB"));
    }
    let source = repo
        .odb()
        .with_stream(&entry.oid, |stream| Ok(read_source_text(stream.reader)))
        .context(Operation("reading source blob"))?
        .ok_or_else(|| fail("missing source blob"))?
        .context(Operation("reading commit source"))?;
    Ok(CommitSource {
        id: id.to_string(),
        source,
    })
}

pub(super) fn load(target: &SessionTarget, request: &Request) -> FilesResult<LoadedFiles> {
    let repo = target
        .open()
        .context(FilesError::Operation("opening Files repository"))
        .attach_with(|| target.worktree().display().to_string())?;
    let paths = tracked_paths(&repo)?;
    // Return membership without choosing a fallback preview. The reducer owns
    // the visible order and can request the actual selection after replacing it.
    let Some(selected) = request
        .path
        .as_ref()
        .filter(|path| paths.binary_search(path).is_ok())
    else {
        return Ok(LoadedFiles {
            paths,
            path: None,
            content: Content::Unavailable("No tracked file selected".into()),
        });
    };
    let content = match request.mode {
        Mode::Source => read_source(
            repo.work_tree().unwrap_or_else(|| target.worktree()),
            selected,
        )
        .map(Content::Source),
        Mode::History => file_history(&repo, selected).map(Content::History),
    }
    .attach_with(|| stored_path_label(&storage_string(selected)).into_owned())
    .unwrap_or_else(|error| Content::Unavailable(error_summary(&error)));
    Ok(LoadedFiles {
        paths,
        path: Some(selected.clone()),
        content,
    })
}

pub(super) fn file_history(repo: &Repository, path: &[u8]) -> FilesResult<Vec<FileCommit>> {
    use grit_lib::{
        ident::parse_signature,
        progress::{CancelToken, NullProgress},
        revwalk::rev_list::{OrderingMode, RevListOptions},
    };

    let walk = repo.revwalk();
    let history = walk
        .walk(
            "HEAD",
            &RevListOptions::default().with_ordering(OrderingMode::DateOrderWalk),
            &mut NullProgress,
            &CancelToken::never(),
        )
        .context(FilesError::Operation("traversing file history"))?;
    // Git path-limited log simplifies merges differently. Keep the same exact path
    // comparison against each visited commit's first parent, ignoring mode-only changes.
    let path_at = |tree: ObjectId| {
        repo.odb()
            .tree_entry_at_path(&tree, path)
            .ok()
            .flatten()
            .map(|entry| entry.oid)
    };
    let mut rows = Vec::new();
    for id in history.commits {
        let commit = repo
            .objects()
            .read_commit(&id)
            .context(FilesError::Operation("reading file history commit"))
            .attach_with(|| id.to_string())?;
        let current = path_at(commit.tree);
        let previous = commit
            .parents
            .first()
            .map(|id| {
                repo.objects()
                    .commit_tree(id)
                    .context(FilesError::Operation("reading parent tree"))
                    .attach_with(|| id.to_string())
            })
            .transpose()?
            .and_then(path_at);
        if current != previous {
            rows.push(FileCommit {
                id: id.to_string(),
                author: parse_signature(&commit.author)
                    .map_or_else(|| "?".into(), |author| author.name),
                subject: commit_subject_pretty(&commit.message),
            });
        }
    }
    Ok(rows)
}
