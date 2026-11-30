use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TrySendError, bounded, unbounded};
#[cfg(not(feature = "grit-read"))]
use git2::Repository;
#[cfg(feature = "grit-read")]
use grit_lib::{
    index::IndexLoadOptions,
    progress::{CancelToken, NullProgress},
    repo::Repository,
    repo_relpath::storage_bytes,
    status::{UntrackedCachePolicy, UntrackedOptions},
};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use rootcause::{Report, prelude::ResultExt};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use thiserror::Error;

#[cfg(feature = "grit-read")]
use crate::repository::grit_read::discover;

const EVENT_CAPACITY: usize = 1;
const DEBOUNCE: Duration = Duration::from_millis(150);
const RECEIVE_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Debug, Error)]
pub(crate) enum WatchError {
    #[error("repository watcher unavailable")]
    Unavailable,
    #[error("repository watcher error")]
    Event,
    #[error("repository watcher rebuild failed")]
    Rebuild,
    #[error("repository watcher path discovery failed")]
    Paths,
}

#[derive(Debug)]
pub enum RepositoryEvent {
    Status,
    History,
    Failure(Report<WatchError>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RefreshScope {
    #[default]
    None,
    Status,
    History,
}

impl RefreshScope {
    pub(crate) fn merge(&mut self, other: Self) {
        if other > *self {
            *self = other;
        }
    }

    fn event(self) -> Option<RepositoryEvent> {
        match self {
            Self::None => None,
            Self::Status => Some(RepositoryEvent::Status),
            Self::History => Some(RepositoryEvent::History),
        }
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct WatchSpec {
    path: PathBuf,
    mode: RecursiveMode,
}

#[derive(Default)]
struct BatchOutcome {
    scope: RefreshScope,
    rebuild: bool,
    failure: Option<Report<WatchError>>,
}

impl BatchOutcome {
    fn merge(&mut self, other: Self) {
        self.scope.merge(other.scope);
        self.rebuild |= other.rebuild;
        if other.failure.is_some() {
            self.failure = other.failure;
        }
    }
}

struct EventSink {
    sender: Sender<RepositoryEvent>,
    pending_scope: RefreshScope,
    pending_failure: Option<Report<WatchError>>,
}

impl EventSink {
    fn report(&mut self, message: Report<WatchError>) {
        self.pending_failure = Some(message);
    }

    fn refresh(&mut self, scope: RefreshScope) {
        self.pending_scope.merge(scope);
    }

    fn flush(&mut self) {
        if let Some(message) = self.pending_failure.take() {
            match self.sender.try_send(RepositoryEvent::Failure(message)) {
                Ok(()) => {}
                Err(TrySendError::Full(RepositoryEvent::Failure(message))) => {
                    self.pending_failure = Some(message);
                    return;
                }
                Err(TrySendError::Disconnected(_) | TrySendError::Full(_)) => return,
            }
        }
        let Some(event) = self.pending_scope.event() else {
            return;
        };
        match self.sender.try_send(event) {
            Ok(()) => self.pending_scope = RefreshScope::None,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {}
        }
    }
}

pub struct RepositoryWatcher {
    pub events: Receiver<RepositoryEvent>,
    stop: Sender<()>,
    thread: Option<thread::JoinHandle<()>>,
}

impl RepositoryWatcher {
    pub fn start(root: PathBuf) -> Self {
        let (events_tx, events) = bounded(EVENT_CAPACITY);
        let (stop, stop_rx) = bounded(1);
        let thread = thread::spawn(move || run(&root, events_tx, &stop_rx));
        Self {
            events,
            stop,
            thread: Some(thread),
        }
    }
}

impl RepositoryWatcher {
    fn stop(&mut self) {
        let _ = self.stop.try_send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for RepositoryWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(not(feature = "grit-read"))]
fn discover(root: &Path) -> Result<Repository, git2::Error> {
    Repository::discover(root)
}

fn run(root: &Path, events: Sender<RepositoryEvent>, stop: &Receiver<()>) {
    let (raw_tx, raw_rx) = unbounded();
    let mut sink = EventSink {
        sender: events,
        pending_scope: RefreshScope::None,
        pending_failure: None,
    };
    let mut watcher = match RecommendedWatcher::new(
        move |event: notify::Result<Event>| {
            let _ = raw_tx.send(event);
        },
        Config::default(),
    ) {
        Ok(watcher) => watcher,
        Err(error) => {
            sink.report(
                Report::<_>::new(error)
                    .context(WatchError::Unavailable)
                    .attach(root.display().to_string()),
            );
            sink.flush();
            return;
        }
    };
    let repository = match discover(root) {
        Ok(repository) => repository,
        Err(error) => {
            sink.report(
                Report::<_>::new(error)
                    .context(WatchError::Unavailable)
                    .attach(root.display().to_string()),
            );
            sink.flush();
            return;
        }
    };
    #[cfg(feature = "grit-read")]
    let (git_dir, common_dir) = (repository.git_dir(), repository.common_git_dir());
    #[cfg(not(feature = "grit-read"))]
    let (git_dir, common_dir) = (repository.path(), repository.commondir());
    let mut installed = HashSet::new();
    update_watches(
        &mut watcher,
        &repository,
        root,
        git_dir,
        common_dir,
        &mut installed,
        &mut sink,
    );

    loop {
        if stop.try_recv().is_ok() {
            break;
        }
        sink.flush();
        let first = match raw_rx.recv_timeout(RECEIVE_INTERVAL) {
            Ok(event) => event,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let outcome = collect_batch(first, &raw_rx, git_dir, common_dir);
        if let Some(failure) = outcome.failure {
            sink.report(failure);
        }
        if outcome.rebuild {
            update_watches(
                &mut watcher,
                &repository,
                root,
                git_dir,
                common_dir,
                &mut installed,
                &mut sink,
            );
        }
        sink.refresh(outcome.scope);
    }
}

fn collect_batch(
    first: notify::Result<Event>,
    raw: &Receiver<notify::Result<Event>>,
    git_dir: &Path,
    common_dir: &Path,
) -> BatchOutcome {
    let deadline = Instant::now() + DEBOUNCE;
    let mut outcome = classify_result(first, git_dir, common_dir);
    while let Some(wait) = deadline.checked_duration_since(Instant::now()) {
        match raw.recv_timeout(wait) {
            Ok(event) => outcome.merge(classify_result(event, git_dir, common_dir)),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
        }
    }
    outcome
}

fn classify_result(
    result: notify::Result<Event>,
    git_dir: &Path,
    common_dir: &Path,
) -> BatchOutcome {
    match result {
        Ok(event) if !matches!(event.kind, EventKind::Access(_)) => {
            classify(&event, git_dir, common_dir)
        }
        Ok(_) => BatchOutcome::default(),
        Err(error) => BatchOutcome {
            scope: RefreshScope::History,
            rebuild: true,
            failure: Some(Report::<_>::new(error).context(WatchError::Event)),
        },
    }
}

fn update_watches(
    watcher: &mut RecommendedWatcher,
    repository: &Repository,
    root: &Path,
    git_dir: &Path,
    common_dir: &Path,
    installed: &mut HashSet<WatchSpec>,
    sink: &mut EventSink,
) {
    let desired = desired_watches(repository, root, git_dir, common_dir, sink);
    if let Err(error) = replace_watches(watcher, installed, desired) {
        sink.report(error);
    }
}

fn desired_watches(
    repository: &Repository,
    root: &Path,
    git_dir: &Path,
    common_dir: &Path,
    sink: &mut EventSink,
) -> HashSet<WatchSpec> {
    let mut watches = HashSet::from([WatchSpec {
        path: root.to_path_buf(),
        mode: RecursiveMode::NonRecursive,
    }]);
    watches.extend(metadata_watches(git_dir, common_dir));
    if let Err(error) = add_worktree_watches(repository, root, &mut watches) {
        sink.report(error.attach(root.display().to_string()));
    }
    watches
}

#[cfg(feature = "grit-read")]
fn add_worktree_watches(
    repository: &Repository,
    root: &Path,
    watches: &mut HashSet<WatchSpec>,
) -> Result<(), Report<WatchError>> {
    // This handle outlives individual batches. Refresh ignore-related config on rebuild.
    repository
        .reload_config()
        .context(WatchError::Paths)
        .attach("reloading watcher configuration")?;
    let mut index = repository
        .index()
        .load(&IndexLoadOptions::default().without_shared_index_freshening())
        .context(WatchError::Paths)
        .attach("loading watcher index")?;
    for entry in index.entries() {
        add_byte_path_parents(root, &entry.path, watches);
    }

    // Directory coverage must not depend on whether the UI displays untracked rows.
    let (untracked, _) = repository
        .status()
        .untracked(
            &mut index,
            &UntrackedOptions::default()
                .with_show_all(true)
                .with_cache(UntrackedCachePolicy::Skip),
            &mut NullProgress,
            &CancelToken::never(),
        )
        .context(WatchError::Paths)
        .attach("discovering untracked watch paths")?;
    for stored in &untracked {
        // An embedded repository is a single entry, not another tree to watch.
        add_byte_path_parents(root, &storage_bytes(stored.trim_end_matches('/')), watches);
    }
    Ok(())
}

#[cfg(feature = "grit-read")]
fn add_byte_path_parents(root: &Path, bytes: &[u8], watches: &mut HashSet<WatchSpec>) {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        add_parent_watches(root, Path::new(std::ffi::OsStr::from_bytes(bytes)), watches);
    }
    #[cfg(not(unix))]
    if let Ok(path) = std::str::from_utf8(bytes) {
        add_parent_watches(root, Path::new(path), watches);
    }
}

#[cfg(not(feature = "grit-read"))]
fn add_worktree_watches(
    repository: &Repository,
    root: &Path,
    watches: &mut HashSet<WatchSpec>,
) -> Result<(), Report<WatchError>> {
    for entry in repository.index().context(WatchError::Paths)?.iter() {
        if let Ok(path) = std::str::from_utf8(&entry.path) {
            add_parent_watches(root, Path::new(path), watches);
        }
    }

    let mut options = git2::StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false);
    for entry in repository
        .statuses(Some(&mut options))
        .context(WatchError::Paths)?
        .iter()
    {
        if let Ok(path) = entry.path() {
            add_parent_watches(root, Path::new(path), watches);
        }
    }
    Ok(())
}

fn add_parent_watches(root: &Path, relative: &Path, watches: &mut HashSet<WatchSpec>) {
    if relative
        .components()
        .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return;
    }
    let Some(parent) = relative.parent() else {
        return;
    };
    let mut current = root.to_path_buf();
    for component in parent.components() {
        current.push(component);
        let Ok(metadata) = std::fs::symlink_metadata(&current) else {
            break;
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            break;
        }
        watches.insert(WatchSpec {
            path: current.clone(),
            mode: RecursiveMode::NonRecursive,
        });
    }
}

fn metadata_watches(git_dir: &Path, common_dir: &Path) -> HashSet<WatchSpec> {
    let mut watches = HashSet::new();
    for path in [git_dir, common_dir] {
        if path.is_dir() {
            watches.insert(WatchSpec {
                path: path.to_path_buf(),
                mode: RecursiveMode::NonRecursive,
            });
        }
    }
    #[cfg(feature = "grit-read")]
    {
        let info = common_dir.join("info");
        if std::fs::symlink_metadata(&info).is_ok_and(|metadata| metadata.is_dir()) {
            watches.insert(WatchSpec {
                path: info,
                mode: RecursiveMode::NonRecursive,
            });
        }
    }
    for path in [git_dir.join("refs"), common_dir.join("refs")] {
        if path.is_dir() {
            watches.insert(WatchSpec {
                path,
                mode: RecursiveMode::Recursive,
            });
        }
    }
    watches
}

fn replace_watches(
    watcher: &mut RecommendedWatcher,
    installed: &mut HashSet<WatchSpec>,
    desired: HashSet<WatchSpec>,
) -> Result<(), Report<WatchError>> {
    let additions = desired.difference(installed).cloned().collect::<Vec<_>>();
    let mut added: Vec<WatchSpec> = Vec::new();
    for watch in additions {
        if let Err(error) = watcher.watch(&watch.path, watch.mode) {
            for watch in added {
                let _ = watcher.unwatch(&watch.path);
            }
            return Err(error)
                .context(WatchError::Rebuild)
                .attach_with(|| watch.path.display().to_string());
        }
        added.push(watch);
    }
    let removals = installed.difference(&desired).cloned().collect::<Vec<_>>();
    for watch in removals {
        if let Err(error) = watcher.unwatch(&watch.path) {
            installed.extend(added);
            return Err(error)
                .context(WatchError::Rebuild)
                .attach_with(|| watch.path.display().to_string());
        }
        installed.remove(&watch);
    }
    *installed = desired;
    Ok(())
}

fn classify(event: &Event, git_dir: &Path, common_dir: &Path) -> BatchOutcome {
    let mut outcome = BatchOutcome {
        rebuild: matches!(
            event.kind,
            EventKind::Create(_)
                | EventKind::Remove(_)
                | EventKind::Modify(notify::event::ModifyKind::Name(_))
        ),
        ..BatchOutcome::default()
    };
    for path in &event.paths {
        #[cfg(feature = "grit-read")]
        if path.file_name().is_some_and(|name| name == ".gitignore")
            || path == &common_dir.join("config")
            || path == &common_dir.join("info/exclude")
            || path == &git_dir.join("config.worktree")
        {
            outcome.rebuild = true;
        }
        let scope = if path == &git_dir.join("index") {
            outcome.rebuild = true;
            RefreshScope::Status
        } else if path.starts_with(git_dir) || path.starts_with(common_dir) {
            let relative = path
                .strip_prefix(common_dir)
                .or_else(|_| path.strip_prefix(git_dir))
                .ok();
            if path == &git_dir.join("HEAD")
                || relative.is_some_and(|path| {
                    path == Path::new("HEAD")
                        || path == Path::new("packed-refs")
                        || path.starts_with("refs")
                })
            {
                RefreshScope::History
            } else {
                RefreshScope::Status
            }
        } else {
            RefreshScope::Status
        };
        outcome.scope.merge(scope);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_scope_only_upgrades() {
        let mut scope = RefreshScope::Status;
        scope.merge(RefreshScope::History);
        scope.merge(RefreshScope::Status);
        assert_eq!(scope, RefreshScope::History);
    }

    #[test]
    fn metadata_watches_are_deduplicated_for_normal_worktrees() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let git_dir = directory.path().join(".git");
        std::fs::create_dir_all(git_dir.join("refs")).expect("Git metadata directory");

        let watches = metadata_watches(&git_dir, &git_dir);

        assert_eq!(watches.len(), 2);
        assert!(watches.contains(&WatchSpec {
            path: git_dir,
            mode: RecursiveMode::NonRecursive
        }));
    }

    #[test]
    fn worktree_watches_include_visible_paths_and_exclude_ignored_trees() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let fixture = git2::Repository::init(root).expect("repository fixture");
        std::fs::create_dir_all(root.join("src")).expect("source directory");
        std::fs::create_dir_all(root.join("scratch/deep")).expect("untracked directory");
        std::fs::create_dir_all(root.join("node_modules/package")).expect("ignored directory");
        std::fs::write(root.join(".gitignore"), "node_modules/\n").expect("ignore file");
        std::fs::write(root.join("src/lib.rs"), "").expect("tracked file");
        std::fs::write(root.join("scratch/deep/file"), "").expect("untracked file");
        std::fs::write(root.join("node_modules/package/file"), "").expect("ignored file");
        let mut index = fixture.index().expect("index");
        index
            .add_path(Path::new(".gitignore"))
            .expect("track ignore file");
        index
            .add_path(Path::new("src/lib.rs"))
            .expect("track source file");
        index.write().expect("write index");

        let repository = discover(root).expect("discover repository");
        let mut watches = HashSet::new();
        add_worktree_watches(&repository, root, &mut watches).expect("discover watches");

        for path in ["src", "scratch", "scratch/deep"] {
            assert!(watches.contains(&WatchSpec {
                path: root.join(path),
                mode: RecursiveMode::NonRecursive,
            }));
        }
        assert!(
            !watches
                .iter()
                .any(|watch| watch.path.starts_with(root.join("node_modules")))
        );
    }
}
