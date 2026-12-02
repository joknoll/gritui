mod highlight;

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
use rootcause::{Report, prelude::ResultExt};

use super::{
    BulkScope, Command, CommitKind, Completion, Mutation, OperationKind, RepositoryError,
    RepositoryResult, SyntaxTarget, branches, commit, commit_diff,
    history::{HistoryTraversal, search_history},
    protocol::RewordPreview,
    remote, revert,
    reword::PendingReword,
    status::{self, StatusDiff, load_diff},
    status_path_label,
};
use highlight::{HighlightJob, run_highlighter, submit_highlight};

const COMMAND_CAPACITY: usize = 64;
const COMPLETION_CAPACITY: usize = 64;

pub struct RepositoryWorker {
    pub commands: Sender<Command>,
    pub completions: Receiver<Completion>,
    highlight_jobs: Option<Sender<HighlightJob>>,
    stopping: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    highlight_thread: Option<thread::JoinHandle<()>>,
}

impl RepositoryWorker {
    pub fn start(root: PathBuf) -> Self {
        let (commands_tx, commands_rx) = bounded(COMMAND_CAPACITY);
        let (completions_tx, completions) = bounded(COMPLETION_CAPACITY);
        let (highlight_jobs, highlight_rx) = bounded(1);
        let stopping = Arc::new(AtomicBool::new(false));
        let worker_stopping = Arc::clone(&stopping);
        let worker_highlight_jobs = highlight_jobs.clone();
        let worker_highlight_rx = highlight_rx.clone();
        let highlight_stopping = Arc::clone(&stopping);
        let highlight_completions = completions_tx.clone();
        let highlight_thread = thread::spawn(move || {
            run_highlighter(&highlight_rx, &highlight_completions, &highlight_stopping);
        });
        let thread = thread::spawn(move || {
            run_worker(
                &root,
                &commands_rx,
                &completions_tx,
                &worker_highlight_jobs,
                &worker_highlight_rx,
                &worker_stopping,
            );
        });
        Self {
            commands: commands_tx,
            completions,
            highlight_jobs: Some(highlight_jobs),
            stopping,
            thread: Some(thread),
            highlight_thread: Some(highlight_thread),
        }
    }
}

impl Drop for RepositoryWorker {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        let mut stop = Command::Stop;
        loop {
            match self.commands.send_timeout(stop, Duration::from_millis(10)) {
                Ok(()) | Err(SendTimeoutError::Disconnected(_)) => break,
                Err(SendTimeoutError::Timeout(returned)) => {
                    stop = returned;
                    while self.completions.try_recv().is_ok() {}
                }
            }
        }
        if let Some(thread) = self.thread.take() {
            join_while_draining(thread, &self.completions);
        }
        self.highlight_jobs.take();
        if let Some(thread) = self.highlight_thread.take() {
            join_while_draining(thread, &self.completions);
        }
    }
}

fn join_while_draining(thread: thread::JoinHandle<()>, completions: &Receiver<Completion>) {
    while !thread.is_finished() {
        while completions.try_recv().is_ok() {}
        thread::sleep(Duration::from_millis(10));
    }
    let _ = thread.join();
}

fn run_worker(
    repo: &Path,
    commands: &Receiver<Command>,
    completions: &Sender<Completion>,
    highlight_jobs: &Sender<HighlightJob>,
    highlight_rx: &Receiver<HighlightJob>,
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
        let file_history_diff = matches!(&command, Command::FileHistoryDiff { .. });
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
                        .ok_or_else(|| Report::new(RepositoryError::ExpiredCursor))?;
                    traversal.page(generation, cursor)
                })();
                Completion::History {
                    generation,
                    cursor,
                    page,
                }
            }
            Command::HistorySearch { generation, query } => search_history(repo, generation, query),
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
            Command::ApplyReword { preview } => {
                if revert.active() {
                    let _ = completions.send(Completion::Mutation {
                        result: Err(Report::new(RepositoryError::Operation(
                            "finish the revert before rewriting history",
                        ))),
                        reworded: None,
                    });
                    continue;
                }
                let outcome = pending_reword
                    .take_if(|(id, _)| *id == preview)
                    .ok_or_else(|| Report::new(RepositoryError::ExpiredRewordPreview))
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
            Command::HistoryDiff {
                generation,
                id,
                path,
            }
            | Command::FileHistoryDiff {
                generation,
                id,
                path,
            } => {
                let result = commit_diff::load(repo, &id, &path);
                let result = result.attach_with(|| format!("{id}:{path}"));
                let highlight = result.as_ref().ok().map(|diff| {
                    let target = if file_history_diff {
                        SyntaxTarget::FileHistory {
                            generation,
                            id: id.clone(),
                            path: path.clone(),
                        }
                    } else {
                        SyntaxTarget::History {
                            generation,
                            id: id.clone(),
                            path: path.clone(),
                        }
                    };
                    HighlightJob {
                        target,
                        path: path.clone(),
                        diff: diff.clone(),
                    }
                });
                let reply = if file_history_diff {
                    Completion::FileHistoryDiff {
                        generation,
                        id,
                        path,
                        result,
                    }
                } else {
                    Completion::HistoryDiff {
                        generation,
                        id,
                        path,
                        result,
                    }
                };
                if let Some(highlight) = highlight {
                    if completions.send(reply).is_err() {
                        break;
                    }
                    submit_highlight(highlight_jobs, highlight_rx, highlight);
                    continue;
                }
                reply
            }
            Command::Diff { generation, key } => match load_diff(repo, &key) {
                Ok(StatusDiff {
                    diff,
                    stage_snapshot,
                    discard_snapshot,
                }) => {
                    if completions
                        .send(Completion::Diff {
                            generation,
                            key: key.clone(),
                            diff: diff.clone(),
                            stage_snapshot,
                            discard_snapshot,
                        })
                        .is_err()
                    {
                        break;
                    }
                    let path = status_path_label(&key.path).into_owned();
                    submit_highlight(
                        highlight_jobs,
                        highlight_rx,
                        HighlightJob {
                            target: SyntaxTarget::Status { generation, key },
                            path,
                            diff,
                        },
                    );
                    continue;
                }
                Err(error) => Completion::DiffUnavailable {
                    generation,
                    key,
                    error,
                },
            },
            Command::Mutate {
                mutation: Mutation::Commit { kind, message },
                ..
            } => {
                let result = if revert.active() {
                    Err(Report::new(RepositoryError::Operation(
                        "finish or abort the active revert before committing",
                    )))
                } else {
                    commit(repo, kind, &message)
                };
                let _ = completions.send(Completion::OperationFinished {
                    kind: OperationKind::Commit,
                    result,
                });
                continue;
            }
            Command::Mutate {
                generation,
                mutation,
            } => {
                let mutation = match mutation {
                    Mutation::StageFile { ref path, .. }
                        if status_targets
                            .as_ref()
                            .is_some_and(|targets| targets.stage.is_collapsed(path)) =>
                    {
                        Mutation::StageBulk(BulkScope::Directory(path.clone()))
                    }
                    other => other,
                };
                if revert.active()
                    && !matches!(
                        &mutation,
                        Mutation::StageFile { .. }
                            | Mutation::StageHunk { .. }
                            | Mutation::StageLine { .. }
                            | Mutation::UnstageFile { .. }
                            | Mutation::UnstageHunk { .. }
                            | Mutation::UnstageLine { .. }
                    )
                {
                    let _ = completions.send(Completion::Mutation {
                        result: Err(Report::new(RepositoryError::Operation(
                            "finish the revert first; only exact staging and unstaging are available",
                        ))),
                        reworded: None,
                    });
                    continue;
                }
                Completion::Mutation {
                    result: mutate(
                        repo,
                        mutation,
                        status_targets.as_ref().map(|targets| (generation, targets)),
                    ),
                    reworded: None,
                }
            }
            Command::PrepareCommit { .. } if revert.active() => {
                Completion::PrepareCommitFailed(Report::new(RepositoryError::Operation(
                    "finish or abort the active revert before committing",
                )))
            }
            Command::PrepareCommit { amend } => prepare_commit(repo, amend),
            Command::Operate(kind) if revert.active() => Completion::OperationFinished {
                kind,
                result: Err(Report::new(RepositoryError::Operation(
                    "finish or abort the active revert first",
                ))),
            },
            Command::Operate(kind) => {
                operate(repo, kind, completions);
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
        status::status(repo, generation, revert).map(|(completion, targets)| {
            *status_targets = Some(targets);
            completion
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

pub(super) fn mutate(
    repo: &Path,
    mutation: Mutation,
    status_targets: Option<(u64, &status::StatusTargets)>,
) -> RepositoryResult<()> {
    if let Some((path, action)) = status::index_file_action(&mutation) {
        let (generation, targets) = status_targets.ok_or_else(|| {
            Report::<RepositoryError>::new(RepositoryError::StatusSelectionChanged)
                .attach(path.to_owned())
        })?;
        return targets.index.apply(repo, generation, path, action);
    }
    match mutation {
        Mutation::StageFile { path, .. }
        | Mutation::UnstageFile { path }
        | Mutation::RevertFile { path, .. } => Err(Report::<RepositoryError>::new(
            RepositoryError::StatusSelectionChanged,
        )
        .attach(path)),
        Mutation::UnstageBulk(scope) => {
            let (generation, targets) = status_targets.ok_or_else(|| {
                Report::<RepositoryError>::new(RepositoryError::StatusSelectionChanged)
                    .attach(scope.label().to_owned())
            })?;
            targets.index.unstage_bulk(repo, generation, &scope)
        }
        Mutation::StageBulk(scope) => {
            let (generation, targets) = status_targets.ok_or_else(|| {
                Report::<RepositoryError>::new(RepositoryError::StatusSelectionChanged)
                    .attach(scope.label().to_owned())
            })?;
            targets.stage.apply(repo, generation, &scope)
        }
        Mutation::StageHunk { key, .. }
        | Mutation::StageLine { key, .. }
        | Mutation::UnstageHunk { key, .. }
        | Mutation::UnstageLine { key, .. } => {
            // Valid keys were handled by the locked index dispatcher above.
            Err(
                Report::<RepositoryError>::new(RepositoryError::StatusSelectionChanged)
                    .attach(key.path),
            )
        }
        Mutation::RevertHunk { key, .. } | Mutation::RevertLine { key, .. } => {
            Err(
                Report::<RepositoryError>::new(RepositoryError::StatusSelectionChanged)
                    .attach(key.path),
            )
        }
        Mutation::Commit { kind, message } => commit(repo, kind, &message),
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

fn operate(repo: &Path, kind: OperationKind, completions: &Sender<Completion>) {
    let _ = completions.send(Completion::OperationOutput(
        format!("{} started\n", kind.label()).into_bytes(),
    ));
    let result = match kind {
        OperationKind::Commit => Err(Report::new(RepositoryError::Operation(
            "commit requires a message",
        ))),
        OperationKind::Fetch => remote::fetch::run(repo, completions),
        OperationKind::Push => remote::push::run(repo, completions),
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
