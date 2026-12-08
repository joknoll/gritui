use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TrySendError, bounded, unbounded};
use notify::{Config, Event, EventKind, RecommendedWatcher, Watcher};
use rootcause::{Report, prelude::ResultExt};
use std::{
    collections::HashSet,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use thiserror::Error;

use super::paths::update_watches;
use crate::repository::{RefreshScope, SessionTarget, classify_path, ticket_store_file};

const EVENT_CAPACITY: usize = 1;
const DEBOUNCE: Duration = Duration::from_millis(150);
const RECEIVE_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Debug, Error)]
pub(crate) enum WatchError {
    #[error("repository watcher unavailable")]
    Unavailable,
    #[error("repository watcher stopped unexpectedly; using polling")]
    Stopped,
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
    /// The local `TicGit` store changed, for example through `ti` in another terminal.
    TicketsChanged,
    Failed(Report<WatchError>),
}

pub(crate) struct RepositoryWatcher {
    pub(crate) events: Receiver<WatchEvent>,
    stop: Sender<()>,
    thread: Option<thread::JoinHandle<()>>,
}

impl RepositoryWatcher {
    pub(crate) fn start(target: SessionTarget) -> Self {
        let (events_tx, events) = bounded(EVENT_CAPACITY);
        let (stop, stop_rx) = bounded(1);
        let thread = thread::spawn(move || run(&target, events_tx, &stop_rx));
        Self {
            events,
            stop,
            thread: Some(thread),
        }
    }

    /// Check once after the event sender disconnects. A reported setup failure is not a panic.
    pub(crate) fn take_thread_panic(&mut self) -> bool {
        if !self
            .thread
            .as_ref()
            .is_some_and(thread::JoinHandle::is_finished)
        {
            return false;
        }
        self.thread
            .take()
            .is_some_and(|thread| thread.join().is_err())
    }
}

impl Drop for RepositoryWatcher {
    fn drop(&mut self) {
        // Full already means a stop is queued; disconnected means the watcher exited.
        match self.stop.try_send(()) {
            Ok(()) | Err(TrySendError::Full(()) | TrySendError::Disconnected(())) => {}
        }
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}

fn run(target: &SessionTarget, events: Sender<WatchEvent>, stop: &Receiver<()>) {
    let (raw_tx, raw_rx) = unbounded();
    let mut sink = EventSink {
        sender: events,
        pending_scope: RefreshScope::None,
        pending_tickets: false,
        pending_failure: None,
    };
    let mut watcher = match open_watcher(raw_tx) {
        Ok(opened) => opened,
        Err(error) => {
            sink.report(error.attach(target.worktree().display().to_string()));
            sink.flush();
            return;
        }
    };
    let (git_dir, common_dir) = (target.git_dir(), target.common_git_dir());
    let mut installed = HashSet::new();
    update_watches(&mut watcher, target, &mut installed, &mut sink);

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
            update_watches(&mut watcher, target, &mut installed, &mut sink);
        }
        sink.refresh(outcome.scope);
        sink.pending_tickets |= outcome.tickets;
    }
}

fn open_watcher(
    raw: Sender<notify::Result<Event>>,
) -> Result<RecommendedWatcher, Report<WatchError>> {
    let forward = move |event: notify::Result<Event>| {
        // The channel is unbounded, so failure means the watcher is already gone.
        drop(raw.send(event));
    };
    RecommendedWatcher::new(forward, Config::default()).context(WatchError::Unavailable)
}

fn collect_batch(
    first: notify::Result<Event>,
    raw: &Receiver<notify::Result<Event>>,
    git_dir: &Path,
    common_dir: &Path,
) -> BatchOutcome {
    let started = Instant::now();
    let mut outcome = classify_result(first, git_dir, common_dir);
    while let Some(wait) = DEBOUNCE.checked_sub(started.elapsed()) {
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
            tickets: true,
            failure: Some(Report::<notify::Error>::new(error).context(WatchError::Event)),
        },
    }
}

#[derive(Default)]
pub(super) struct BatchOutcome {
    pub(super) scope: RefreshScope,
    pub(super) rebuild: bool,
    pub(super) tickets: bool,
    failure: Option<Report<WatchError>>,
}

impl BatchOutcome {
    fn merge(&mut self, other: Self) {
        self.scope.merge(other.scope);
        self.rebuild |= other.rebuild;
        self.tickets |= other.tickets;
        if other.failure.is_some() {
            self.failure = other.failure;
        }
    }
}

pub(super) struct EventSink {
    sender: Sender<WatchEvent>,
    pending_scope: RefreshScope,
    pending_tickets: bool,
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
        if self.pending_tickets {
            match self.sender.try_send(WatchEvent::TicketsChanged) {
                Ok(()) => self.pending_tickets = false,
                Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => return,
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

pub(super) fn classify(event: &Event, git_dir: &Path, common_dir: &Path) -> BatchOutcome {
    let created_or_removed = matches!(
        event.kind,
        EventKind::Create(_)
            | EventKind::Remove(_)
            | EventKind::Modify(notify::event::ModifyKind::Name(_))
    );
    let mut outcome = BatchOutcome::default();
    for path in &event.paths {
        // `ti` creates and removes the store's journal files on every run. They change
        // neither Status nor the watched paths, only the tickets.
        if let Some(data) = ticket_store_file(path, git_dir) {
            outcome.tickets |= data;
            continue;
        }
        let change = classify_path(path, git_dir, common_dir);
        outcome.rebuild |= created_or_removed || change.rebuild;
        outcome.scope.merge(change.scope);
    }
    outcome
}
