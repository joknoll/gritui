//! Reads for the Files view. The index defines membership; content comes from the worktree.
use crate::error_summary::error_summary;
use grit_lib::{
    index::worktree_path_from_index_rel, objects::ObjectId, repo::Repository,
    repo_relpath::storage_string,
};
use rootcause::{Report, prelude::ResultExt};
use thiserror::Error;

use crate::{
    path_label::stored_path_label,
    repository::{commit_subject_pretty, discovery::discover},
};
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    io::Read,
    path::{Component, Path, PathBuf},
    thread,
};

const SOURCE_LIMIT_MIB: u64 = 2;
pub(super) const SOURCE_LIMIT: u64 = SOURCE_LIMIT_MIB * 1024 * 1024;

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
    Blame,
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

pub(crate) struct BlameLine {
    pub(crate) commit: Option<ObjectId>,
    pub(crate) author: String,
    pub(crate) text: String,
}

pub(crate) struct FileCommit {
    pub(crate) id: String,
    pub(crate) author: String,
    pub(crate) subject: String,
}

pub(crate) enum Content {
    Source(Source),
    History(Vec<FileCommit>),
    Blame(Vec<BlameLine>),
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

pub(crate) struct TrackedFileWorker {
    sender: Sender<Request>,
    pending: Receiver<Request>,
    pub(crate) completions: Receiver<FileLoad>,
}

impl TrackedFileWorker {
    pub(crate) fn start(root: PathBuf) -> Self {
        let (sender, pending) = bounded::<Request>(1);
        let requests = pending.clone();
        let (output, completions) = unbounded();
        thread::spawn(move || {
            while let Ok(request) = requests.recv() {
                let completion = match load(&root, &request) {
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
        // Single replaceable read request, independent of the mutation queue.
        let _ = self.pending.try_recv();
        let _ = self.sender.try_send(request);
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
    let mut bytes = Vec::new();
    file.take(SOURCE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .context(FilesError::Operation("reading source file"))?;
    if bytes.len() as u64 > SOURCE_LIMIT {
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

pub(super) fn load(root: &Path, request: &Request) -> FilesResult<LoadedFiles> {
    let repo = discover(root)
        .context(FilesError::Operation("discovering Git repository"))
        .attach_with(|| root.display().to_string())?;
    let paths = tracked_paths(&repo)?;
    let path = request
        .path
        .as_ref()
        .filter(|path| paths.binary_search(path).is_ok())
        .or_else(|| paths.first())
        .cloned();
    let Some(selected) = &path else {
        return Ok(LoadedFiles {
            paths,
            path: None,
            content: Content::Unavailable("No tracked files".into()),
        });
    };
    let content = match request.mode {
        Mode::Source => read_source(root, selected).map(Content::Source),
        Mode::History => file_history(&repo, selected).map(Content::History),
        Mode::Blame => blame(&repo, root, selected).map(Content::Blame),
    }
    .attach_with(|| stored_path_label(&storage_string(selected)).into_owned())
    .unwrap_or_else(|error| Content::Unavailable(error_summary(&error)));
    Ok(LoadedFiles {
        paths,
        path,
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

pub(super) fn blame(repo: &Repository, root: &Path, path: &[u8]) -> FilesResult<Vec<BlameLine>> {
    use grit_lib::{
        blame::{BlameDiffAlgorithm, BlameOptions, build_line_map},
        ident::parse_signature,
        progress::{CancelToken, NullProgress},
        revwalk::ResolveOptions,
    };

    let source = read_source(root, path)?;
    let walk = repo.revwalk();
    let start = walk
        .resolve("HEAD", &ResolveOptions::default())
        .context(FilesError::Operation("finding blame HEAD"))?;
    let tree = repo
        .objects()
        .commit_tree(&start)
        .context(FilesError::Operation("finding committed blame source"))?;
    let blob = repo
        .odb()
        .tree_entry_at_path(&tree, path)
        .context(FilesError::Operation("finding committed blame source"))?
        .ok_or_else(|| Report::new(FilesError::Operation("finding committed blame source")))?
        .oid;
    let committed = repo
        .objects()
        .read(&blob)
        .context(FilesError::Operation("reading committed blame source"))?;
    let base = repo
        .diff()
        .blame(
            &storage_string(path),
            &BlameOptions::default().with_start(Some(start)),
            &mut NullProgress,
            &CancelToken::never(),
        )
        .context(FilesError::Operation("reading file blame"))?;
    // Blame exactly the bytes the source pane shows. Grit's Worktree and Contents
    // modes run clean filters and can change the number or identity of visible lines.
    let before: Vec<_> = committed
        .data
        .split_inclusive(|&byte| byte == b'\n')
        // Source rejects NUL; an invalid UTF-8 line cannot match any source line.
        .map(|bytes| std::str::from_utf8(bytes).unwrap_or("\0"))
        .collect();
    let after: Vec<_> = source.text.split_inclusive('\n').collect();
    let origins = build_line_map(&before, &after, BlameDiffAlgorithm::Myers, false);
    Ok(source
        .lines
        .into_iter()
        .zip(origins)
        .map(|(text, origin)| {
            let commit = origin
                .and_then(|index| base.lines.get(index))
                .map(|line| line.commit);
            let author =
                commit
                    .and_then(|oid| base.commits.get(&oid))
                    .map_or_else(String::new, |info| {
                        parse_signature(&info.author)
                            .map_or_else(|| "?".into(), |author| author.name)
                    });
            BlameLine {
                commit,
                author,
                text,
            }
        })
        .collect())
}
