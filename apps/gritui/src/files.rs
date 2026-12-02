//! Read-only Files adapter. The index defines membership; content comes from the worktree.
use grit_lib::{
    index::worktree_path_from_index_rel, objects::ObjectId, repo::Repository,
    repo_relpath::storage_string,
};
use rootcause::{Report, prelude::ResultExt};
use thiserror::Error;

use crate::repository::{commit_subject_pretty, discovery::discover};

#[derive(Debug, Error)]
#[error("{0}")]
pub(crate) struct FilesError(&'static str);

type FilesResult<T> = Result<T, Report<FilesError>>;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use gritui_highlight::{StyledSpan, SyntaxHighlighter};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    io::Read,
    path::{Component, Path, PathBuf},
    thread,
};

const SOURCE_LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Source,
    History,
    Blame,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub revision: u64,
    pub path: Option<Vec<u8>>,
    pub mode: Mode,
}

pub struct Source {
    pub lines: Vec<String>,
    pub text: String,
    pub snapshot: u64,
}

pub struct BlameLine {
    pub commit: Option<ObjectId>,
    pub author: String,
    pub text: String,
}

pub struct FileCommit {
    pub id: String,
    pub author: String,
    pub subject: String,
}

pub enum Content {
    Source(Source),
    History(Vec<FileCommit>),
    Blame(Vec<BlameLine>),
    Unavailable(String),
}

struct LoadedFiles {
    paths: Vec<Vec<u8>>,
    path: Option<Vec<u8>>,
    content: Content,
}

pub enum Completion {
    Loaded {
        request: Request,
        paths: Vec<Vec<u8>>,
        path: Option<Vec<u8>>,
        content: Content,
    },
    Highlighted {
        request: Request,
        path: Vec<u8>,
        snapshot: u64,
        syntax: Vec<Vec<StyledSpan>>,
    },
    Failed {
        request: Request,
        error: Report<FilesError>,
    },
}

pub struct Worker {
    sender: Sender<Request>,
    pending: Receiver<Request>,
    pub completions: Receiver<Completion>,
}

impl Worker {
    pub fn start(root: PathBuf) -> Self {
        let (sender, pending) = bounded::<Request>(1);
        let requests = pending.clone();
        let (output, completions) = unbounded();
        thread::spawn(move || {
            let highlighter = SyntaxHighlighter::discover().ok();
            let mut cache: Option<(Vec<u8>, u64, Vec<Vec<StyledSpan>>)> = None;
            while let Ok(request) = requests.recv() {
                let result = load(&root, &request);
                match result {
                    Ok(LoadedFiles {
                        paths,
                        path,
                        content,
                    }) => {
                        let highlight = match (&path, &content) {
                            (Some(path), Content::Source(source)) => {
                                Some((path.clone(), source.snapshot, source.text.clone()))
                            }
                            _ => None,
                        };
                        if output
                            .send(Completion::Loaded {
                                request: request.clone(),
                                paths,
                                path,
                                content,
                            })
                            .is_err()
                        {
                            break;
                        }
                        // A newer selection takes priority over parsing an obsolete file.
                        if !requests.is_empty() {
                            continue;
                        }
                        if let Some((path, snapshot, text)) = highlight {
                            let syntax = if let Some((cached_path, cached_snapshot, syntax)) =
                                &cache
                                && cached_path == &path
                                && *cached_snapshot == snapshot
                            {
                                syntax.clone()
                            } else {
                                highlighter
                                    .as_ref()
                                    .and_then(|h| {
                                        let file =
                                            worktree_path_from_index_rel(Path::new(""), &path);
                                        h.highlight_file(&file, &text).ok().flatten()
                                    })
                                    .unwrap_or_default()
                            };
                            cache = Some((path.clone(), snapshot, syntax.clone()));
                            if output
                                .send(Completion::Highlighted {
                                    request,
                                    path,
                                    snapshot,
                                    syntax,
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                    Err(error) => {
                        if output.send(Completion::Failed { request, error }).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Self {
            sender,
            pending,
            completions,
        }
    }

    pub fn request(&self, request: Request) {
        // Single replaceable read request, independent of the mutation queue.
        let _ = self.pending.try_recv();
        let _ = self.sender.try_send(request);
    }
}

fn tracked_paths(repo: &Repository) -> FilesResult<Vec<Vec<u8>>> {
    let mut index = repo
        .index()
        .load(&grit_lib::index::IndexLoadOptions::default())
        .context(FilesError("reading tracked paths"))?;
    let mut paths: Vec<_> = index
        .entries_mut()
        .drain(..)
        .map(|entry| entry.path)
        .collect();
    paths.sort_unstable();
    paths.dedup();
    Ok(paths)
}

fn read_source(root: &Path, path: &[u8]) -> FilesResult<Source> {
    #[cfg(not(unix))]
    std::str::from_utf8(path).context(FilesError("tracked path is not UTF-8"))?;
    let relative = worktree_path_from_index_rel(Path::new(""), path);
    if relative
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(Report::new(FilesError("invalid tracked path")));
    }
    // Do not follow tracked symlinks, including directory components, outside the worktree.
    let mut full = root.to_path_buf();
    for component in relative.components() {
        full.push(component);
        if std::fs::symlink_metadata(&full)
            .context(FilesError("reading source metadata"))
            .attach_with(|| full.display().to_string())?
            .file_type()
            .is_symlink()
        {
            return Err(Report::new(FilesError("symlink content is unavailable")));
        }
    }
    let file = std::fs::File::open(&full)
        .context(FilesError("opening source file"))
        .attach_with(|| full.display().to_string())?;
    let metadata = file
        .metadata()
        .context(FilesError("reading opened source metadata"))?;
    if !metadata.is_file() {
        return Err(Report::new(FilesError("not a regular source file")));
    }
    if metadata.len() > SOURCE_LIMIT {
        return Err(Report::new(FilesError(
            "source exceeds 2 MiB; file notes only",
        )));
    }
    let mut bytes = Vec::new();
    file.take(SOURCE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .context(FilesError("reading source file"))?;
    if bytes.len() as u64 > SOURCE_LIMIT {
        return Err(Report::new(FilesError(
            "source exceeds 2 MiB; file notes only",
        )));
    }
    if bytes.contains(&0) {
        return Err(Report::new(FilesError("binary content; file notes only")));
    }
    let text =
        String::from_utf8(bytes).context(FilesError("non-UTF-8 content; file notes only"))?;
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    Ok(Source {
        lines: text.lines().map(str::to_owned).collect(),
        text,
        snapshot: hash.finish(),
    })
}

fn load(root: &Path, request: &Request) -> FilesResult<LoadedFiles> {
    let repo = discover(root)
        .context(FilesError("discovering Git repository"))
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
    .attach_with(|| crate::repository::status_path_label(&storage_string(selected)).into_owned())
    .unwrap_or_else(|error| Content::Unavailable(error.to_string()));
    Ok(LoadedFiles {
        paths,
        path,
        content,
    })
}

fn file_history(repo: &Repository, path: &[u8]) -> FilesResult<Vec<FileCommit>> {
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
        .context(FilesError("traversing file history"))?;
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
            .context(FilesError("reading file history commit"))
            .attach_with(|| id.to_string())?;
        let current = path_at(commit.tree);
        let previous = commit
            .parents
            .first()
            .map(|id| {
                repo.objects()
                    .commit_tree(id)
                    .context(FilesError("reading parent tree"))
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

fn blame(repo: &Repository, root: &Path, path: &[u8]) -> FilesResult<Vec<BlameLine>> {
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
        .context(FilesError("finding blame HEAD"))?;
    let tree = repo
        .objects()
        .commit_tree(&start)
        .context(FilesError("finding committed blame source"))?;
    let blob = repo
        .odb()
        .tree_entry_at_path(&tree, path)
        .context(FilesError("finding committed blame source"))?
        .ok_or_else(|| Report::new(FilesError("finding committed blame source")))?
        .oid;
    let committed = repo
        .objects()
        .read(&blob)
        .context(FilesError("reading committed blame source"))?;
    let base = repo
        .diff()
        .blame(
            &storage_string(path),
            &BlameOptions::default().with_start(Some(start)),
            &mut NullProgress,
            &CancelToken::never(),
        )
        .context(FilesError("reading file blame"))?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::tests::{git, init_repo, stage_and_commit};

    #[test]
    fn tracked_membership_and_dirty_source_are_independent() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        std::fs::write(dir.path().join("tracked"), "original\n").unwrap();
        git(dir.path(), &["add", "--", "tracked"]);
        std::fs::write(dir.path().join("tracked"), "edited\n").unwrap();
        std::fs::write(dir.path().join("untracked"), "ignore").unwrap();
        let LoadedFiles { paths, content, .. } = load(
            dir.path(),
            &Request {
                revision: 1,
                path: None,
                mode: Mode::Source,
            },
        )
        .unwrap();
        assert_eq!(paths, vec![b"tracked".to_vec()]);
        assert!(matches!(content, Content::Source(source) if source.lines == ["edited"]));
        std::fs::remove_file(dir.path().join("tracked")).unwrap();
        let LoadedFiles { paths, content, .. } = load(
            dir.path(),
            &Request {
                revision: 2,
                path: None,
                mode: Mode::Source,
            },
        )
        .unwrap();
        assert_eq!(paths.len(), 1);
        assert!(matches!(content, Content::Unavailable(_)));
    }

    #[cfg(unix)]
    #[test]
    fn files_source_history_and_blame_use_the_exact_index_path() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

        let dir = tempfile::tempdir().expect("fixture directory");
        let root = dir.path();
        init_repo(root);
        let raw = b"path-\xff";
        let utf8 = "path-�";
        std::fs::write(root.join(OsStr::from_bytes(raw)), "raw source\n").expect("write raw path");
        std::fs::write(root.join(utf8), "other source\n").expect("write UTF-8 path");
        stage_and_commit(root, ".", "initial");
        std::fs::write(root.join(utf8), "other edit\n").expect("edit UTF-8 path");
        stage_and_commit(root, utf8, "only the UTF-8 path changes");
        let mut request = Request {
            revision: 1,
            path: Some(raw.to_vec()),
            mode: Mode::Source,
        };
        let loaded = load(root, &request).expect("load exact source");
        assert_eq!(loaded.paths, [utf8.as_bytes().to_vec(), raw.to_vec()]);
        assert_eq!(loaded.path.as_deref(), Some(raw.as_slice()));
        assert!(
            matches!(loaded.content, Content::Source(source) if source.lines == ["raw source"])
        );
        request.mode = Mode::History;
        assert!(
            matches!(load(root, &request).expect("load exact history").content,
            Content::History(rows) if rows.len() == 1 && rows.first().is_some_and(|row| row.subject == "initial"))
        );
        request.mode = Mode::Blame;
        assert!(
            matches!(load(root, &request).expect("load exact blame").content,
            Content::Blame(lines) if lines.first().is_some_and(|line| line.text == "raw source" && line.commit.is_some()))
        );
    }

    #[test]
    fn history_and_blame_preserve_worktree_edits() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        std::fs::write(dir.path().join("a"), "old\n").unwrap();
        stage_and_commit(dir.path(), "a", "initial");
        let repo = discover(dir.path()).expect("discover fixture repository");
        assert_eq!(file_history(&repo, b"a").unwrap().len(), 1);
        assert!(blame(&repo, dir.path(), b"a").unwrap()[0].commit.is_some());
        std::fs::write(dir.path().join("a"), "edited\n").unwrap();
        let lines = blame(&repo, dir.path(), b"a").unwrap();
        assert!(lines[0].commit.is_none());
        assert_eq!(lines[0].text, "edited");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a")).unwrap(),
            "edited\n"
        );
    }

    #[test]
    fn unavailable_sources_are_not_read_as_text() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("binary"), b"a\0b").unwrap();
        assert!(read_source(dir.path(), b"binary").is_err());
        std::fs::File::create(dir.path().join("large"))
            .unwrap()
            .set_len(SOURCE_LIMIT + 1)
            .unwrap();
        assert!(read_source(dir.path(), b"large").is_err());
        assert!(read_source(dir.path(), b"../outside").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("binary", dir.path().join("link")).unwrap();
            assert!(read_source(dir.path(), b"link").is_err());
        }
    }
}
