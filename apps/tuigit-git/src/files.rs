//! Read-only Files adapter. The index defines membership; content comes from the worktree.
#[cfg(not(feature = "grit-read"))]
use git2::{Oid as ObjectId, Repository};
#[cfg(feature = "grit-read")]
use grit_lib::{objects::ObjectId, repo::Repository};
use rootcause::{Report, prelude::ResultExt};
use thiserror::Error;

#[cfg(feature = "grit-read")]
use crate::repository::grit_read::discover;

#[derive(Debug, Error)]
#[error("{0}")]
pub(crate) struct FilesError(&'static str);

type FilesResult<T> = Result<T, Report<FilesError>>;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    io::Read,
    path::{Component, Path, PathBuf},
    thread,
};
use tuigit_highlight::{StyledSpan, SyntaxHighlighter};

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
    pub path: Option<String>,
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

pub enum Completion {
    Loaded {
        request: Request,
        paths: Vec<PathBuf>,
        path: Option<String>,
        content: Content,
    },
    Highlighted {
        request: Request,
        path: String,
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
            let mut cache: Option<(String, u64, Vec<Vec<StyledSpan>>)> = None;
            while let Ok(request) = requests.recv() {
                let result = load(&root, &request);
                match result {
                    Ok((paths, path, content)) => {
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
                                        h.highlight_file(Path::new(&path), &text).ok().flatten()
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

fn tracked_paths(repo: &Repository) -> FilesResult<Vec<PathBuf>> {
    #[cfg(not(feature = "grit-read"))]
    let index = repo.index().context(FilesError("reading tracked paths"))?;
    #[cfg(feature = "grit-read")]
    let index = repo
        .index()
        .load(&grit_lib::index::IndexLoadOptions::default().without_shared_index_freshening())
        .context(FilesError("reading tracked paths"))?;
    #[cfg(not(feature = "grit-read"))]
    let paths = index.iter().map(|entry| entry.path);
    #[cfg(feature = "grit-read")]
    let paths = index.entries().iter().map(|entry| &entry.path);
    let mut paths = paths
        .map(|bytes| {
            let path = std::str::from_utf8(bytes.as_ref())
                .context(FilesError("tracked path is not UTF-8"))?;
            Ok(PathBuf::from(path))
        })
        .collect::<FilesResult<Vec<_>>>()?;
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn read_source(root: &Path, path: &str) -> FilesResult<Source> {
    let relative = Path::new(path);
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

#[cfg(not(feature = "grit-read"))]
fn discover(root: &Path) -> Result<Repository, git2::Error> {
    Repository::discover(root)
}

fn load(root: &Path, request: &Request) -> FilesResult<(Vec<PathBuf>, Option<String>, Content)> {
    let repo = discover(root)
        .context(FilesError("discovering Git repository"))
        .attach_with(|| root.display().to_string())?;
    let paths = tracked_paths(&repo)?;
    let path = request
        .path
        .as_ref()
        .filter(|path| paths.binary_search(&PathBuf::from(path)).is_ok())
        .cloned()
        .or_else(|| paths.first().map(|p| p.to_string_lossy().into_owned()));
    let Some(selected) = &path else {
        return Ok((paths, None, Content::Unavailable("No tracked files".into())));
    };
    let content = match request.mode {
        Mode::Source => read_source(root, selected).map(Content::Source),
        Mode::History => file_history(&repo, selected).map(Content::History),
        Mode::Blame => blame(&repo, root, selected).map(Content::Blame),
    }
    .attach_with(|| selected.clone())
    .unwrap_or_else(|error| Content::Unavailable(error.to_string()));
    Ok((paths, path, content))
}

#[cfg(feature = "grit-read")]
fn file_history(repo: &Repository, path: &str) -> FilesResult<Vec<FileCommit>> {
    use grit_lib::{
        ident::parse_signature,
        objects::commit_subject_pretty,
        progress::{CancelToken, NullProgress},
        revwalk::{
            ResolveOptions,
            rev_list::{OrderingMode, RevListOptions},
        },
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
        walk.resolve(&format!("{tree}:{path}"), &ResolveOptions::default())
            .ok()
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
                subject: commit_subject_pretty(commit.message.trim_start_matches('\n')),
            });
        }
    }
    Ok(rows)
}

#[cfg(not(feature = "grit-read"))]
fn file_history(repo: &Repository, path: &str) -> FilesResult<Vec<FileCommit>> {
    let mut walk = repo
        .revwalk()
        .context(FilesError("starting file history traversal"))?;
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)
        .context(FilesError("setting file history sort order"))?;
    walk.push_head()
        .context(FilesError("finding history HEAD"))?;
    let mut rows = Vec::new();
    for id in walk {
        let commit = repo
            .find_commit(id.context(FilesError("traversing history"))?)
            .context(FilesError("looking up file history commit"))?;
        let tree = commit
            .tree()
            .context(FilesError("reading file history tree"))?;
        let current = tree.get_path(Path::new(path)).ok().map(|e| e.id());
        let changed = if commit.parent_count() == 0 {
            current.is_some()
        } else {
            let parent = commit
                .parent(0)
                .and_then(|commit| commit.tree())
                .context(FilesError("reading parent tree"))?;
            current != parent.get_path(Path::new(path)).ok().map(|e| e.id())
        };
        if changed {
            rows.push(FileCommit {
                id: commit.id().to_string(),
                author: commit.author().name().unwrap_or("?").to_owned(),
                subject: commit.summary().ok().flatten().unwrap_or("").to_owned(),
            });
        }
    }
    Ok(rows)
}

#[cfg(feature = "grit-read")]
fn blame(repo: &Repository, root: &Path, path: &str) -> FilesResult<Vec<BlameLine>> {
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
    let blob = walk
        .resolve(&format!("{start}:{path}"), &ResolveOptions::default())
        .context(FilesError("finding committed blame source"))?;
    let committed = repo
        .objects()
        .read(&blob)
        .context(FilesError("reading committed blame source"))?;
    let base = repo
        .diff()
        .blame(
            path,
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

#[cfg(not(feature = "grit-read"))]
fn blame(repo: &Repository, root: &Path, path: &str) -> FilesResult<Vec<BlameLine>> {
    let source = read_source(root, path)?;
    let base = repo
        .blame_file(Path::new(path), None)
        .context(FilesError("reading file blame"))?;
    let blame = base
        .blame_buffer(source.text.as_bytes())
        .context(FilesError("blaming worktree contents"))?;
    Ok(source
        .lines
        .into_iter()
        .enumerate()
        .map(|(index, text)| {
            let hunk = blame.get_line(index + 1);
            BlameLine {
                commit: hunk
                    .as_ref()
                    .map(git2::BlameHunk::final_commit_id)
                    .filter(|oid| !oid.is_zero()),
                author: hunk
                    .and_then(|h| {
                        h.final_signature()
                            .map(|s| s.name().unwrap_or("?").to_owned())
                    })
                    .unwrap_or_default(),
                text,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tracked_membership_and_dirty_source_are_independent() {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        std::fs::write(dir.path().join("tracked"), "original\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("tracked")).unwrap();
        index.write().unwrap();
        std::fs::write(dir.path().join("tracked"), "edited\n").unwrap();
        std::fs::write(dir.path().join("untracked"), "ignore").unwrap();
        let (paths, _, content) = load(
            dir.path(),
            &Request {
                revision: 1,
                path: None,
                mode: Mode::Source,
            },
        )
        .unwrap();
        assert_eq!(paths, vec![PathBuf::from("tracked")]);
        assert!(matches!(content, Content::Source(source) if source.lines == ["edited"]));
        std::fs::remove_file(dir.path().join("tracked")).unwrap();
        let (paths, _, content) = load(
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

    #[test]
    fn history_and_blame_preserve_worktree_edits() {
        let dir = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        std::fs::write(dir.path().join("a"), "old\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("a")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let signature = git2::Signature::now("Author", "a@example.com").unwrap();
        repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
            .unwrap();
        let repo = discover(dir.path()).expect("discover fixture repository");
        assert_eq!(file_history(&repo, "a").unwrap().len(), 1);
        assert!(blame(&repo, dir.path(), "a").unwrap()[0].commit.is_some());
        std::fs::write(dir.path().join("a"), "edited\n").unwrap();
        let lines = blame(&repo, dir.path(), "a").unwrap();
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
        assert!(read_source(dir.path(), "binary").is_err());
        std::fs::File::create(dir.path().join("large"))
            .unwrap()
            .set_len(SOURCE_LIMIT + 1)
            .unwrap();
        assert!(read_source(dir.path(), "large").is_err());
        assert!(read_source(dir.path(), "../outside").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("binary", dir.path().join("link")).unwrap();
            assert!(read_source(dir.path(), "link").is_err());
        }
    }
}
