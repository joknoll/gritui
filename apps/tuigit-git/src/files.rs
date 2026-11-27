//! Read-only Files adapter. The index defines membership; content comes from the worktree.
use rootcause::{Report, prelude::ResultExt};
use thiserror::Error;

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
    pub commit: git2::Oid,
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

pub struct State {
    pub worker: Worker,
    pub tree: crate::file_tree::FileTree,
    pub request: Request,
    pub path: Option<String>,
    pub content: Content,
    pub syntax: Vec<Vec<StyledSpan>>,
    pub selected: usize,
    pub horizontal: usize,
    pub source_focus: bool,
    pub visual: Option<usize>,
    pub pending_g: bool,
    pub history_selected: usize,
    pub history_diff: Option<asyncgit::FileDiff>,
    pub history_syntax: Vec<Vec<StyledSpan>>,
    pub history_diff_revision: u64,
    pub history_error: Option<String>,
}

impl State {
    pub fn new(root: PathBuf) -> Self {
        Self {
            history_selected: 0,
            history_diff: None,
            history_syntax: Vec::new(),
            history_diff_revision: 0,
            history_error: None,
            worker: Worker::start(root),
            tree: crate::file_tree::FileTree::default(),
            request: Request {
                revision: 0,
                path: None,
                mode: Mode::Source,
            },
            path: None,
            content: Content::Unavailable("Loading tracked files".into()),
            syntax: Vec::new(),
            selected: 0,
            horizontal: 0,
            source_focus: false,
            visual: None,
            pending_g: false,
        }
    }

    pub fn reload(&mut self) {
        self.request.revision = self.request.revision.wrapping_add(1);
        self.request.path = self
            .tree
            .selected_file()
            .map(|file| file.full_path_str().to_owned())
            .or_else(|| self.path.clone());
        self.history_diff_revision = self.history_diff_revision.wrapping_add(1);
        self.history_diff = None;
        self.history_syntax.clear();
        self.history_error = None;
        self.path = None;
        self.content = Content::Unavailable("Loading".into());
        self.syntax.clear();
        self.visual = None;
        self.worker.request(self.request.clone());
    }

    pub fn len(&self) -> usize {
        match &self.content {
            Content::Source(source) => source.lines.len(),
            Content::History(rows) => rows.len(),
            Content::Blame(rows) => rows.len(),
            Content::Unavailable(_) => 0,
        }
    }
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

fn tracked_paths(repo: &git2::Repository) -> FilesResult<Vec<PathBuf>> {
    let mut paths = repo
        .index()
        .context(FilesError("reading tracked paths"))?
        .iter()
        .map(|entry| {
            let path = std::str::from_utf8(&entry.path)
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

fn load(root: &Path, request: &Request) -> FilesResult<(Vec<PathBuf>, Option<String>, Content)> {
    let repo = git2::Repository::discover(root)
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

fn file_history(repo: &git2::Repository, path: &str) -> FilesResult<Vec<FileCommit>> {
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

fn blame(repo: &git2::Repository, root: &Path, path: &str) -> FilesResult<Vec<BlameLine>> {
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
                    .map_or(git2::Oid::ZERO_SHA1, git2::BlameHunk::final_commit_id),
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
        assert_eq!(file_history(&repo, "a").unwrap().len(), 1);
        assert!(!blame(&repo, dir.path(), "a").unwrap()[0].commit.is_zero());
        std::fs::write(dir.path().join("a"), "edited\n").unwrap();
        let lines = blame(&repo, dir.path(), "a").unwrap();
        assert!(lines[0].commit.is_zero());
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
