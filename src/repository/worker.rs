use std::{
    path::{Path, PathBuf},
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
    Command, CommitKind, Completion, EditAction, FileEdit, Mutation, OperationKind, PathScope,
    RemoteOperation, RepositoryError, RepositoryResult, branches, commit, diff,
    error::{
        HISTORY_CURSOR_EXPIRED, REVERT_ALLOWS_EXACT_EDITS, REWORD_PREVIEW_EXPIRED, fail,
        selection_changed,
    },
    log::{self, HistoryTraversal},
    remote, revert,
    reword::{PendingReword, RewordPreview},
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
    pub(crate) fn start(root: PathBuf) -> Self {
        let (commands, queued) = bounded(COMMAND_CAPACITY);
        let (sender, completions) = bounded(COMPLETION_CAPACITY);
        let stopping = Arc::new(AtomicBool::new(false));
        let worker_stopping = Arc::clone(&stopping);
        let thread = thread::spawn(move || run_worker(&root, &queued, &sender, &worker_stopping));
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
        // The worker blocks on a full completion queue, so keep draining until it exits.
        if let Some(thread) = self.thread.take() {
            while !thread.is_finished() {
                while self.completions.try_recv().is_ok() {}
                thread::sleep(SHUTDOWN_POLL);
            }
            let _ = thread.join();
        }
    }
}

fn run_worker(
    repo: &Path,
    commands: &Receiver<Command>,
    completions: &Sender<Completion>,
    stopping: &AtomicBool,
) {
    let mut history = None;
    let mut history_session = 0_u64;
    let mut reword_preview = 0_u64;
    let mut pending_reword = None;
    let mut status_targets = None;
    let mut revert = revert::RevertWorker::default();
    while let Ok(command) = commands.recv() {
        if stopping.load(Ordering::Acquire) {
            break;
        }
        let completion = match command {
            Command::Refresh { generation } => {
                history = None;
                refresh(repo, generation, &mut status_targets, &mut revert)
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
            Command::Revert(command) => Completion::Revert(revert.handle(repo, command)),
            Command::PrepareReword { id, message } => {
                pending_reword = None;
                let prepared = PendingReword::prepare(repo, id, message);
                let result = prepared.map(|(pending, prompt)| {
                    reword_preview = reword_preview.wrapping_add(1);
                    pending_reword = Some((reword_preview, pending));
                    RewordPreview {
                        id: reword_preview,
                        prompt,
                    }
                });
                Completion::RewordPrepared(result)
            }
            Command::ApplyReword { .. } if revert.active() => Completion::Mutation {
                result: Err(fail("finish the revert before rewriting history")),
                reworded: None,
            },
            Command::ApplyReword { preview } => {
                let outcome = pending_reword
                    .take_if(|(id, _)| *id == preview)
                    .ok_or_else(|| fail(REWORD_PREVIEW_EXPIRED))
                    .and_then(|(_, pending)| pending.apply());
                match outcome {
                    Ok(id) => Completion::Mutation {
                        result: Ok(()),
                        reworded: Some(id),
                    },
                    Err(error) => Completion::Mutation {
                        result: Err(error),
                        reworded: None,
                    },
                }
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
            Command::Diff { generation, key } => {
                let result = load_diff(repo, &key);
                Completion::Diff {
                    generation,
                    key,
                    result,
                }
            }
            Command::Commit { kind, message } => Completion::OperationFinished {
                kind: OperationKind::Commit,
                result: if revert.active() {
                    Err(fail("finish or abort the active revert before committing"))
                } else {
                    commit(repo, kind, &message)
                },
            },
            Command::Mutate {
                generation,
                mutation,
            } => Completion::Mutation {
                result: mutate(
                    repo,
                    mutation,
                    status_targets.as_ref().map(|targets| (generation, targets)),
                    revert.active(),
                ),
                reworded: None,
            },
            Command::PrepareCommit { .. } if revert.active() => Completion::PrepareCommitFailed(
                fail("finish or abort the active revert before committing"),
            ),
            Command::PrepareCommit { amend } => prepare_commit(repo, amend),
            Command::Operate(operation) if revert.active() => Completion::OperationFinished {
                kind: operation.into(),
                result: Err(fail("finish or abort the active revert first")),
            },
            Command::Operate(operation) => {
                operate(repo, operation, completions);
                continue;
            }
            Command::Stop => break,
        };
        if completions.send(completion).is_err() {
            break;
        }
    }
}

fn refresh(
    repo: &Path,
    generation: u64,
    status_targets: &mut Option<status::StatusTargets>,
    revert: &mut revert::RevertWorker,
) -> Completion {
    let result = {
        *status_targets = None;
        status::status(repo, generation, revert).map(|(rows, targets)| {
            *status_targets = Some(targets);
            let status::StatusRows {
                unstaged,
                staged,
                renames,
                revert,
            } = rows;
            Completion::Status {
                generation,
                unstaged,
                staged,
                renames,
                revert,
            }
        })
    };
    result
        .attach_with(|| repo.display().to_string())
        .unwrap_or_else(|error| Completion::RefreshFailed { generation, error })
}

fn load_branches(repo: &Path, generation: u64) -> Completion {
    let entries = branches::list(repo).attach_with(|| repo.display().to_string());
    Completion::Branches {
        generation,
        entries,
    }
}

/// Applies one mutation against the Status snapshot of `generation`. While a revert is
/// active, only exact staging and unstaging are allowed.
pub(super) fn mutate(
    repo: &Path,
    mutation: Mutation,
    status_targets: Option<(u64, &status::StatusTargets)>,
    reverting: bool,
) -> RepositoryResult<()> {
    match mutation {
        Mutation::Edit(edit) => edit_file(repo, &edit, status_targets, reverting),
        _ if reverting => Err(fail(REVERT_ALLOWS_EXACT_EDITS)),
        Mutation::UnstageBulk(scope) => {
            let (generation, targets) = status_targets
                .ok_or_else(|| selection_changed().attach(scope.label().to_owned()))?;
            targets.index.unstage_bulk(repo, generation, &scope)
        }
        Mutation::StageBulk(scope) => {
            let (generation, targets) = status_targets
                .ok_or_else(|| selection_changed().attach(scope.label().to_owned()))?;
            targets.stage.apply(repo, generation, &scope)
        }
        Mutation::CheckoutBranch { selection } => branches::checkout(repo, &selection),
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
        Mutation::SoftReset {
            target,
            branch,
            observed_tip,
        } => branches::soft_reset(repo, &branch, &observed_tip, &target),
        Mutation::MixedReset {
            target,
            branch,
            observed_tip,
        } => branches::mixed_reset(repo, &branch, &observed_tip, &target),
    }
}

/// A collapsed untracked directory in Status has no exact entry: staging it stages the files
/// below it, which a revert does not allow.
fn edit_file(
    repo: &Path,
    edit: &FileEdit,
    status_targets: Option<(u64, &status::StatusTargets)>,
    reverting: bool,
) -> RepositoryResult<()> {
    if reverting
        && matches!(
            edit.action,
            EditAction::Discard { .. } | EditAction::DiscardPart { .. }
        )
    {
        return Err(fail(REVERT_ALLOWS_EXACT_EDITS));
    }
    let (generation, targets) =
        status_targets.ok_or_else(|| selection_changed().attach(edit.path.clone()))?;
    if matches!(edit.action, EditAction::Stage) && targets.stage.is_collapsed(&edit.path) {
        if reverting {
            return Err(fail(REVERT_ALLOWS_EXACT_EDITS));
        }
        let scope = PathScope::Directory(edit.path.clone());
        return targets.stage.apply(repo, generation, &scope);
    }
    targets.index.apply(repo, generation, edit)
}

fn prepare_commit(repo: &Path, amend: bool) -> Completion {
    let result = commit::prepare(repo, amend);
    match result.context(RepositoryError::Operation("opening commit editor failed")) {
        Ok(prepared) => Completion::PreparedCommit {
            kind: prepared
                .expected_amend
                .map_or(CommitKind::Normal, CommitKind::Amend),
            message: prepared.message,
        },
        Err(error) => Completion::PrepareCommitFailed(error),
    }
}

fn operate(repo: &Path, operation: RemoteOperation, completions: &Sender<Completion>) {
    let kind = OperationKind::from(operation);
    let _ = completions.send(Completion::OperationOutput(
        format!("{} started\n", kind.label()).into_bytes(),
    ));
    let result = match operation {
        RemoteOperation::Fetch => remote::fetch::run(repo, completions),
        RemoteOperation::Push => remote::push::run(repo, completions),
    };
    let _ = completions.send(Completion::OperationFinished { kind, result });
}

pub(super) fn commit(repo: &Path, kind: CommitKind, message: &str) -> RepositoryResult<()> {
    let expected_amend = match kind {
        CommitKind::Normal => None,
        CommitKind::Amend(approved) => Some(approved),
    };
    commit::submit(repo, expected_amend, message)
        .context(RepositoryError::Operation("committing changes"))
}
