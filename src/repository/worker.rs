use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use crossbeam_channel::{Receiver, SendTimeoutError, Sender, bounded};
use rootcause::prelude::ResultExt;

use super::{
    Command, CommitKind, Completion, EditAction, FileEdit, Mutation, MutationOutcome,
    OperationKind, PathScope, RemoteOperation, RepositoryError, RepositoryResult, SessionTarget,
    branches, commit, comparison, diff,
    error::{HISTORY_CURSOR_EXPIRED, REWORD_PREVIEW_EXPIRED, fail, selection_changed},
    files,
    log::{self, HistoryTraversal},
    remote, revert,
    reword::PendingReword,
    worktree::{self as status, load_diff},
};

const COMMAND_CAPACITY: usize = 64;
const COMPLETION_CAPACITY: usize = 64;
const SHUTDOWN_POLL: Duration = Duration::from_millis(10);

pub(crate) struct RepositoryWorker {
    pub(crate) commands: Sender<Command>,
    pub(crate) completions: Receiver<Completion>,
    stopping: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl RepositoryWorker {
    pub(crate) fn start(target: SessionTarget) -> Self {
        let (commands, queued) = bounded(COMMAND_CAPACITY);
        let (sender, completions) = bounded(COMPLETION_CAPACITY);
        let stopping = Arc::new(AtomicBool::new(false));
        let worker_stopping = Arc::clone(&stopping);
        let thread = thread::spawn(move || run_worker(&target, &queued, &sender, &worker_stopping));
        Self {
            commands,
            completions,
            stopping,
            thread: Some(thread),
        }
    }
}

impl Drop for RepositoryWorker {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        let mut stop = Command::Stop;
        loop {
            match self.commands.send_timeout(stop, SHUTDOWN_POLL) {
                Ok(()) | Err(SendTimeoutError::Disconnected(_)) => break,
                Err(SendTimeoutError::Timeout(returned)) => {
                    stop = returned;
                    while self.completions.try_recv().is_ok() {}
                }
            }
        }
        // Worker blocks on full completion queue, so keep draining until it exits.
        if let Some(thread) = self.thread.take() {
            while !thread.is_finished() {
                while self.completions.try_recv().is_ok() {}
                thread::sleep(SHUTDOWN_POLL);
            }
            // Session is already ending; departed worker cannot answer more work.
            drop(thread.join());
        }
    }
}

fn run_worker(
    repo: &SessionTarget,
    commands: &Receiver<Command>,
    completions: &Sender<Completion>,
    stopping: &AtomicBool,
) {
    let mut history = None;
    let mut history_session = 0_u64;
    let mut pending_reword = None;
    let mut status_targets = None;
    let mut divergence = None;
    let mut revert = revert::RevertWorker::default();
    while let Ok(command) = commands.recv() {
        if stopping.load(Ordering::Acquire) {
            break;
        }
        let completion = match command {
            // Traversal outlives Status refreshes; newer History generation replaces it.
            Command::Refresh { generation } => {
                refresh(repo, generation, &mut status_targets, &mut divergence)
            }
            Command::History { generation, cursor } => {
                let page = (|| {
                    if cursor.is_none() {
                        history_session = history_session.wrapping_add(1);
                        history = Some(HistoryTraversal::new(repo, generation, history_session)?);
                    }
                    let traversal = history
                        .as_mut()
                        .ok_or_else(|| fail(HISTORY_CURSOR_EXPIRED))?;
                    traversal.page(generation, cursor)
                })();
                Completion::History {
                    generation,
                    cursor,
                    page,
                }
            }
            Command::HistorySearch { generation, query } => Completion::HistorySearch {
                generation,
                ids: log::search(repo, &query),
                query,
            },
            Command::Branches { generation } => load_branches(repo, generation),
            Command::Tickets => Completion::Tickets(super::tickets::load(repo)),
            Command::TicketWrite { receipt, write } => Completion::TicketWritten {
                receipt,
                result: super::tickets::write(repo, &write),
            },
            Command::Revert(command) => Completion::Revert(revert.handle(repo, command)),
            Command::BranchComparison { revision, base } => Completion::BranchComparison {
                revision,
                result: comparison::load(repo, &base),
            },
            Command::BranchComparisonDiff { revision, file } => Completion::BranchComparisonDiff {
                revision,
                result: comparison::load_file(repo, *file),
            },
            Command::CommitSource {
                revision,
                id,
                path,
                parent,
            } => Completion::CommitSource {
                revision,
                result: files::commit_source(repo, &id, &path, parent),
            },
            Command::PrepareReword {
                revision,
                id,
                message,
            } => {
                pending_reword = None;
                let prepared = PendingReword::prepare(repo, id, message);
                let result = prepared.map(|(pending, prompt)| {
                    pending_reword = Some((revision, pending));
                    prompt
                });
                Completion::RewordPrepared { revision, result }
            }
            Command::ApplyReword { receipt, preview } => {
                let result = pending_reword
                    .take_if(|(id, _)| *id == preview)
                    .ok_or_else(|| fail(REWORD_PREVIEW_EXPIRED))
                    .and_then(|(_, pending)| pending.apply(repo))
                    .map(MutationOutcome::Reworded);
                Completion::Mutation { receipt, result }
            }
            Command::CommitFileDiff {
                origin,
                revision,
                id,
                path,
            } => {
                let result =
                    diff::tree::load(repo, &id, &path).attach_with(|| format!("{id}:{path}"));
                Completion::CommitFileDiff {
                    origin,
                    revision,
                    id,
                    path,
                    result,
                }
            }
            Command::Diff(request) => {
                let result = load_diff(repo, &request.key).map(Box::new);
                Completion::Diff { request, result }
            }
            Command::Commit { kind, message } => Completion::OperationFinished {
                kind: OperationKind::Commit,
                result: commit(repo, kind, &message),
            },
            Command::Mutate {
                receipt,
                generation,
                mutation,
            } => Completion::Mutation {
                receipt,
                result: mutate(
                    repo,
                    mutation,
                    status_targets.as_ref().map(|targets| (generation, targets)),
                )
                .map(|()| MutationOutcome::Applied),
            },
            Command::PrepareCommit { amend } => prepare_commit(repo, amend),
            Command::Operate(operation) => operate(repo, operation, completions),
            Command::Stop => break,
        };
        if completions.send(completion).is_err() {
            break;
        }
    }
}

fn refresh(
    repo: &SessionTarget,
    generation: u64,
    status_targets: &mut Option<status::StatusTargets>,
    divergence: &mut Option<status::Divergence>,
) -> Completion {
    let result = {
        *status_targets = None;
        status::scan_status(repo, generation, divergence).map(|(rows, targets)| {
            *status_targets = Some(targets);
            let status::StatusRows {
                head,
                tracking,
                unstaged,
                staged,
                revert,
            } = rows;
            Completion::Status {
                generation,
                head,
                tracking,
                unstaged,
                staged,
                revert,
            }
        })
    };
    result
        .attach_with(|| repo.worktree().display().to_string())
        .unwrap_or_else(|error| Completion::RefreshFailed { generation, error })
}

fn load_branches(repo: &SessionTarget, generation: u64) -> Completion {
    let entries = branches::list(repo).attach_with(|| repo.worktree().display().to_string());
    Completion::Branches {
        generation,
        entries,
    }
}

/// Applies one mutation; Status edits need the snapshot of the generation they were chosen in.
pub(super) fn mutate(
    repo: &SessionTarget,
    mutation: Mutation,
    status_targets: Option<(u64, &status::StatusTargets)>,
) -> RepositoryResult<()> {
    let status = status_targets
        .and_then(|(generation, targets)| (generation == targets.generation).then_some(targets));
    let status = |label: &str| {
        status.ok_or_else(|| {
            selection_changed()
                .attach("status generation no longer matches")
                .attach(label.to_owned())
        })
    };
    match mutation {
        Mutation::Edit(edit) => edit_file(repo, &edit, status(&edit.path)?),
        Mutation::UnstageBulk(scope) => status(scope.label())?
            .index
            .unstage_bulk(repo, &scope)
            .attach_with(|| scope.label().to_owned()),
        Mutation::StageBulk(scope) => status(scope.label())?
            .stage
            .apply(repo, &scope)
            .attach_with(|| scope.label().to_owned()),
        Mutation::CheckoutBranch { reference } => branches::checkout(repo, &reference),
        Mutation::CreateBranch {
            name,
            target,
            checkout,
            upstream,
        } => branches::create(repo, &name, &target, upstream.as_deref(), checkout),
        Mutation::RenameBranch { reference, name } => branches::rename(repo, &reference, &name),
        Mutation::DeleteBranch {
            reference,
            observed_tip,
        } => branches::delete(repo, &reference, &observed_tip),
        Mutation::Reset {
            kind,
            target,
            branch,
            observed_tip,
        } => branches::reset(repo, &branch, &observed_tip, &target, kind),
    }
}

/// Collapsed untracked directory in Status has no exact entry: staging it stages files below it.
fn edit_file(
    repo: &SessionTarget,
    edit: &FileEdit,
    targets: &status::StatusTargets,
) -> RepositoryResult<()> {
    if edit
        .action
        .opening_generation()
        .is_some_and(|opening| opening != targets.generation)
    {
        return Err(selection_changed()
            .attach("status generation no longer matches")
            .attach(edit.path.clone()));
    }
    let result =
        if matches!(edit.action, EditAction::Stage) && targets.stage.is_collapsed(&edit.path) {
            let scope = PathScope::Directory(edit.path.clone());
            targets.stage.apply(repo, &scope)
        } else {
            targets.index.apply(repo, &edit.path, &edit.action)
        };
    result.attach_with(|| edit.path.clone())
}

fn prepare_commit(repo: &SessionTarget, amend: bool) -> Completion {
    let result = commit::prepare(repo, amend);
    match result.context(RepositoryError::Operation("opening commit editor failed")) {
        Ok((kind, message)) => Completion::PreparedCommit { kind, message },
        Err(error) => Completion::PrepareCommitFailed(error),
    }
}

fn operate(
    repo: &SessionTarget,
    operation: RemoteOperation,
    completions: &Sender<Completion>,
) -> Completion {
    let kind = OperationKind::from(operation);
    // Keep accepted operation running even if UI has stopped taking output.
    drop(completions.send(Completion::OperationOutput(
        format!("{} started\n", kind.label()).into_bytes(),
    )));
    let result = match operation {
        RemoteOperation::Fetch => remote::fetch::run(repo, completions),
        RemoteOperation::Push => remote::push::run(repo, completions),
        RemoteOperation::TicketSync => super::tickets::sync(repo, completions),
    };
    Completion::OperationFinished { kind, result }
}

pub(super) fn commit(
    repo: &SessionTarget,
    kind: CommitKind,
    message: &str,
) -> RepositoryResult<()> {
    commit::submit(repo, kind, message).context(RepositoryError::Operation("committing changes"))
}
