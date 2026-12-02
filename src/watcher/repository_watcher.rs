use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TrySendError, bounded, unbounded};
use grit_lib::repo::Repository;
use notify::{Config, Event, EventKind, RecommendedWatcher, Watcher};
use rootcause::{Report, prelude::ResultExt};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use thiserror::Error;

use super::watches::update_watches;
use crate::{app::RefreshScope, repository::discovery::discover};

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

/// What the watcher reports; the runtime turns it into an app message.
pub(crate) enum WatchEvent {
    Changed(RefreshScope),
    Failed(Report<WatchError>),
}

pub(crate) struct RepositoryWatcher {
    pub(crate) events: Receiver<WatchEvent>,
    stop: Sender<()>,
    thread: Option<thread::JoinHandle<()>>,
}

impl RepositoryWatcher {
    pub(crate) fn start(root: PathBuf) -> Self {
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

impl Drop for RepositoryWatcher {
    fn drop(&mut self) {
        let _ = self.stop.try_send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(root: &Path, events: Sender<WatchEvent>, stop: &Receiver<()>) {
    let (raw_tx, raw_rx) = unbounded();
    let mut sink = EventSink {
        sender: events,
        pending_scope: RefreshScope::None,
        pending_failure: None,
    };
    let (mut watcher, repository) = match open_watcher(root, raw_tx) {
        Ok(opened) => opened,
        Err(error) => {
            sink.report(error.attach(root.display().to_string()));
            sink.flush();
            return;
        }
    };
    let (git_dir, common_dir) = (repository.git_dir(), repository.common_git_dir());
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

fn open_watcher(
    root: &Path,
    raw: Sender<notify::Result<Event>>,
) -> Result<(RecommendedWatcher, Repository), Report<WatchError>> {
    let forward = move |event: notify::Result<Event>| {
        let _ = raw.send(event);
    };
    let watcher =
        RecommendedWatcher::new(forward, Config::default()).context(WatchError::Unavailable)?;
    let repository = discover(root).context(WatchError::Unavailable)?;
    Ok((watcher, repository))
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
            failure: Some(Report::<notify::Error>::new(error).context(WatchError::Event)),
        },
    }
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

pub(super) struct EventSink {
    sender: Sender<WatchEvent>,
    pending_scope: RefreshScope,
    pending_failure: Option<Report<WatchError>>,
}

impl EventSink {
    pub(super) fn report(&mut self, failure: Report<WatchError>) {
        self.pending_failure = Some(failure);
    }

    fn refresh(&mut self, scope: RefreshScope) {
        self.pending_scope.merge(scope);
    }

    fn flush(&mut self) {
        if let Some(message) = self.pending_failure.take() {
            match self.sender.try_send(WatchEvent::Failed(message)) {
                Ok(()) => {}
                Err(TrySendError::Full(WatchEvent::Failed(message))) => {
                    self.pending_failure = Some(message);
                    return;
                }
                Err(TrySendError::Disconnected(_) | TrySendError::Full(_)) => return,
            }
        }
        if self.pending_scope == RefreshScope::None {
            return;
        }
        match self
            .sender
            .try_send(WatchEvent::Changed(self.pending_scope))
        {
            Ok(()) => self.pending_scope = RefreshScope::None,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {}
        }
    }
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
