#[cfg(feature = "grit-read")]
mod branch_edit;
#[cfg(feature = "grit-read")]
mod commit;
#[cfg(feature = "grit-read")]
mod commit_diff;
#[cfg(feature = "grit-read")]
pub(crate) mod discovery;
#[cfg(feature = "grit-read")]
mod history;
#[cfg(feature = "grit-read")]
mod revert;
#[cfg(feature = "grit-read")]
mod reword;
#[cfg(feature = "grit-read")]
mod status;
#[cfg(feature = "grit-read")]
pub(crate) use history::commit_subject_pretty;
#[cfg(feature = "grit-read")]
pub use revert::{RevertCommand, RevertEditor, RevertEvent, RevertStatus, UNMANAGED_REVERT};
#[cfg(not(feature = "grit-read"))]
mod legacy_reword;
mod legacy_values;
mod model;
#[cfg(feature = "grit-read")]
mod remote;
#[cfg(feature = "grit-read")]
pub(crate) use remote::push::{PushBlocked, PushPreview, PushResult};

use legacy_values::repo_path as legacy_repo_path;
pub(crate) use model::{
    DiffLine, DiffLinePosition, DiffLineType, FileDiff, Hunk, StatusItem, StatusItemType,
};

#[cfg(not(feature = "grit-read"))]
use legacy_reword::PendingReword;
#[cfg(feature = "grit-read")]
use {
    history::{HistoryTraversal, search_history},
    reword::PendingReword,
};

use asyncgit::sync;
#[cfg(not(feature = "grit-read"))]
use asyncgit::sync::{CommitId, HookResult, PrepareCommitMsgSource, RepoPath, StatusType};
#[cfg(feature = "grit-read")]
use grit_lib::objects::ObjectId as AmendCommitId;

#[cfg(not(feature = "grit-read"))]
type AmendCommitId = CommitId;
use crossbeam_channel::{Receiver, SendTimeoutError, Sender, TrySendError, bounded};
use rootcause::{Report, prelude::ResultExt};
use std::{
    borrow::Cow,
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use thiserror::Error;
use tuigit_highlight::{StyledSpan, SyntaxHighlighter};

const COMMAND_CAPACITY: usize = 64;
const COMPLETION_CAPACITY: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffKey {
    pub path: String,
    pub staged: bool,
}

/// The displayed diff and both repository-form byte sides used to build it.
#[cfg(feature = "grit-read")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StageSnapshot {
    display: u64,
    index_oid: grit_lib::objects::ObjectId,
    index_mode: grit_lib::objects::FileMode,
    worktree_oid: grit_lib::objects::ObjectId,
    worktree_mode: grit_lib::objects::FileMode,
}

#[cfg(feature = "grit-read")]
pub(crate) use status::discard_partial::{DiscardApproval, DiscardDiffSnapshot};

#[cfg(feature = "grit-read")]
pub(crate) fn status_diff_snapshot(diff: &FileDiff) -> u64 {
    let mut hasher = DefaultHasher::new();
    diff.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn status_path_label(path: &str) -> Cow<'_, str> {
    #[cfg(feature = "grit-read")]
    if let Cow::Owned(bytes) = grit_lib::repo_relpath::storage_bytes(path) {
        return Cow::Owned(
            String::from_utf8(bytes)
                .unwrap_or_else(|_| grit_lib::repo_relpath::display(path, true)),
        );
    }
    Cow::Borrowed(path)
}

pub(crate) fn status_worktree_path(root: &Path, path: &str) -> (PathBuf, String) {
    #[cfg(feature = "grit-read")]
    let absolute = grit_lib::repo_relpath::worktree_abs(root, path);
    #[cfg(not(feature = "grit-read"))]
    let absolute = root.join(path);
    (absolute, status_path_label(path).into_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationKind {
    Commit,
    Fetch,
    Push,
}

impl OperationKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Fetch => "fetch",
            Self::Push => "push",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum CommitKind {
    Normal,
    Amend(AmendCommitId),
    #[cfg(not(feature = "grit-read"))]
    Revert,
    #[cfg(feature = "grit-read")]
    PreparedRevert {
        operation: u64,
        editor: u64,
    },
}

/// With Grit, bulk unstage selects captured staged Status paths, not a pathspec.
#[derive(Clone, Debug)]
pub enum UnstageScope {
    AllStaged,
    /// The stored repo-relative directory name; only strict descendants are selected.
    Directory {
        stored_prefix: String,
    },
}

impl UnstageScope {
    #[cfg(feature = "grit-read")]
    fn label(&self) -> &str {
        match self {
            Self::AllStaged => "all staged Status paths",
            Self::Directory { stored_prefix } => stored_prefix,
        }
    }

    #[cfg(not(feature = "grit-read"))]
    fn legacy_pathspec(&self) -> &str {
        match self {
            Self::AllStaged => "*",
            Self::Directory { stored_prefix } => stored_prefix,
        }
    }
}

/// Bulk Grit edits use the current Status snapshot, not pathspecs.
#[derive(Clone, Debug)]
pub enum BulkScope {
    All,
    /// A stored repo-relative directory; only strict file descendants are in scope.
    Directory(String),
}

impl BulkScope {
    #[cfg(feature = "grit-read")]
    fn label(&self) -> &str {
        match self {
            Self::All => "all status paths",
            Self::Directory(path) => path,
        }
    }

    #[cfg(not(feature = "grit-read"))]
    fn legacy_pathspec(&self) -> &str {
        match self {
            Self::All => "*",
            Self::Directory(path) => path,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Mutation {
    StageFile {
        path: String,
        status: StatusItemType,
    },
    UnstageFile {
        path: String,
    },
    StageBulk(BulkScope),
    UnstageBulk(UnstageScope),
    StageHunk {
        key: DiffKey,
        hash: u64,
        #[cfg(feature = "grit-read")]
        snapshot: Option<StageSnapshot>,
    },
    UnstageHunk {
        key: DiffKey,
        hash: u64,
        #[cfg(feature = "grit-read")]
        snapshot: u64,
    },
    StageLine {
        key: DiffKey,
        line: DiffLinePosition,
        #[cfg(feature = "grit-read")]
        snapshot: Option<StageSnapshot>,
    },
    UnstageLine {
        key: DiffKey,
        line: DiffLinePosition,
        #[cfg(feature = "grit-read")]
        snapshot: u64,
    },
    RevertFile {
        path: String,
        #[cfg(feature = "grit-read")]
        opening_generation: u64,
    },
    RevertHunk {
        key: DiffKey,
        hash: u64,
        #[cfg(feature = "grit-read")]
        approval: DiscardApproval,
    },
    RevertLine {
        key: DiffKey,
        line: DiffLinePosition,
        #[cfg(feature = "grit-read")]
        approval: DiscardApproval,
    },
    Commit {
        kind: CommitKind,
        message: String,
    },
    CheckoutBranch {
        selection: CheckoutSelection,
    },
    CreateBranch {
        name: String,
        target: String,
        checkout: bool,
        upstream: Option<String>,
    },
    RenameBranch {
        reference: String,
        name: String,
    },
    DeleteBranch {
        reference: String,
    },
    SoftReset {
        target: String,
        #[cfg(feature = "grit-read")]
        branch: String,
        #[cfg(feature = "grit-read")]
        observed_tip: String,
    },
    MixedReset {
        target: String,
        #[cfg(feature = "grit-read")]
        branch: String,
        #[cfg(feature = "grit-read")]
        observed_tip: String,
    },
    #[cfg(not(feature = "grit-read"))]
    AbortRevert,
}

#[derive(Clone, Debug)]
pub struct CheckoutSelection {
    pub name: String,
    pub reference: String,
    pub observed_tip: String,
}

#[derive(Clone, Debug)]
pub struct BranchEntry {
    pub name: String,
    pub reference: String,
    pub id: String,
    pub subject: String,
    pub is_local: bool,
    pub is_head: bool,
    pub upstream: Option<String>,
}

#[derive(Clone, Debug)]
pub struct HistoryFile {
    pub path: String,
    pub status: char,
}

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub id: String,
    pub parents: Vec<String>,
    pub subject: String,
    pub message: String,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub time_offset_minutes: i32,
    pub decorations: Vec<String>,
    pub files: Vec<HistoryFile>,
}

const HISTORY_PAGE_SIZE: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryCursor {
    session: u64,
    offset: usize,
}

#[derive(Debug)]
pub struct HistoryPage {
    pub entries: Vec<HistoryEntry>,
    pub next: Option<HistoryCursor>,
}

pub enum Command {
    Refresh {
        generation: u64,
    },
    History {
        generation: u64,
        cursor: Option<HistoryCursor>,
    },
    HistorySearch {
        generation: u64,
        query: String,
    },
    Branches {
        generation: u64,
    },
    #[cfg(not(feature = "grit-read"))]
    PrepareRevert {
        id: String,
    },
    #[cfg(feature = "grit-read")]
    Revert(RevertCommand),
    HistoryDiff {
        generation: u64,
        id: String,
        path: String,
    },
    FileHistoryDiff {
        generation: u64,
        id: String,
        path: String,
    },
    PrepareReword {
        id: String,
        message: String,
    },
    ApplyReword {
        preview: u64,
    },
    Diff {
        generation: u64,
        key: DiffKey,
    },
    Mutate {
        generation: u64,
        mutation: Mutation,
    },
    PrepareCommit {
        amend: bool,
    },
    Operate(OperationKind),
    #[cfg(feature = "grit-read")]
    PreparePush,
    #[cfg(feature = "grit-read")]
    ApplyPush(u64),
    #[cfg(feature = "grit-read")]
    DiscardPush(u64),
    Stop,
}

#[derive(Clone, Debug)]
pub enum SyntaxTarget {
    Status {
        generation: u64,
        key: DiffKey,
    },
    History {
        generation: u64,
        id: String,
        path: String,
    },
    FileHistory {
        generation: u64,
        id: String,
        path: String,
    },
}

#[derive(Debug, Error)]
pub(crate) enum RepositoryError {
    #[error("{0}")]
    Operation(&'static str),
    #[cfg(feature = "grit-read")]
    #[error("{name}: {detail}")]
    CommitHook { name: &'static str, detail: String },
    #[cfg(feature = "grit-read")]
    #[error("{0}")]
    Fetch(grit_lib::repo_handles::GuardedFetchError),
    #[error("history cursor expired")]
    ExpiredCursor,
    #[error("reword preview expired; prepare it again")]
    ExpiredRewordPreview,
    #[cfg(feature = "grit-read")]
    #[error("reword target changed since preview; prepare it again")]
    RewordTargetChanged,
    #[cfg(feature = "grit-read")]
    #[error("status selection changed; refresh and select the file again")]
    StatusSelectionChanged,
}

pub(crate) type RepositoryResult<T> = Result<T, Report<RepositoryError>>;

pub struct RewordPreview {
    pub id: u64,
    pub prompt: String,
}

pub enum Completion {
    Status {
        generation: u64,
        unstaged: Vec<StatusItem>,
        staged: Vec<StatusItem>,
        renames: Vec<(String, String)>,
        skipped_clean_filters: usize,
        #[cfg(feature = "grit-read")]
        revert: RevertStatus,
    },
    History {
        generation: u64,
        cursor: Option<HistoryCursor>,
        page: RepositoryResult<HistoryPage>,
    },
    HistorySearch {
        generation: u64,
        query: String,
        ids: RepositoryResult<Vec<String>>,
    },
    Branches {
        generation: u64,
        entries: RepositoryResult<Vec<BranchEntry>>,
    },
    #[cfg(not(feature = "grit-read"))]
    RevertPrepared {
        result: RepositoryResult<String>,
    },
    #[cfg(feature = "grit-read")]
    Revert(RevertEvent),
    HistoryDiff {
        generation: u64,
        id: String,
        path: String,
        result: RepositoryResult<FileDiff>,
    },
    FileHistoryDiff {
        generation: u64,
        id: String,
        path: String,
        result: RepositoryResult<FileDiff>,
    },
    RewordPrepared(RepositoryResult<RewordPreview>),
    Diff {
        generation: u64,
        key: DiffKey,
        diff: FileDiff,
        #[cfg(feature = "grit-read")]
        stage_snapshot: Option<StageSnapshot>,
        #[cfg(feature = "grit-read")]
        discard_snapshot: Option<Arc<DiscardDiffSnapshot>>,
    },
    DiffUnavailable {
        generation: u64,
        key: DiffKey,
        error: Report<RepositoryError>,
    },
    DiffSyntax {
        target: SyntaxTarget,
        syntax: Vec<Vec<StyledSpan>>,
    },
    PreparedCommit {
        kind: CommitKind,
        message: String,
        warning: Option<String>,
    },
    PrepareCommitFailed(Report<RepositoryError>),
    Mutation {
        result: RepositoryResult<()>,
        reworded: Option<String>,
    },
    #[cfg(feature = "grit-read")]
    PushPrepared(Result<PushPreview, PushBlocked>),
    #[cfg(feature = "grit-read")]
    PushFinished(PushResult),
    OperationOutput(Vec<u8>),
    OperationFinished {
        kind: OperationKind,
        result: RepositoryResult<()>,
    },
    RefreshFailed {
        generation: u64,
        error: Report<RepositoryError>,
    },
}

struct HighlightJob {
    target: SyntaxTarget,
    path: String,
    diff: FileDiff,
}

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
    // The legacy libgit2 cursor borrows its repository; Grit owns the traversal.
    #[cfg(not(feature = "grit-read"))]
    let history_repository = git2::Repository::discover(repo);
    let mut history = None;
    let mut history_session = 0_u64;
    let mut reword_preview = 0_u64;
    let mut pending_reword = None;
    #[cfg(feature = "grit-read")]
    let mut status_targets = None;
    #[cfg(feature = "grit-read")]
    let mut revert = revert::RevertWorker::default();
    #[cfg(feature = "grit-read")]
    let mut push = remote::push::PushWorker::default();
    while let Ok(command) = commands.recv() {
        if stopping.load(Ordering::Acquire) {
            break;
        }
        let file_history_diff = matches!(&command, Command::FileHistoryDiff { .. });
        let completion = match command {
            Command::Refresh { generation } => {
                history = None;
                refresh(
                    repo,
                    generation,
                    #[cfg(feature = "grit-read")]
                    &mut status_targets,
                    #[cfg(feature = "grit-read")]
                    &mut revert,
                )
            }
            Command::History { generation, cursor } => {
                let page = (|| {
                    if cursor.is_none() {
                        #[cfg(feature = "grit-read")]
                        let repository = repo;
                        #[cfg(not(feature = "grit-read"))]
                        let repository = history_repository
                            .as_ref()
                            .map_err(|error| {
                                git2::Error::new(error.code(), error.class(), error.message())
                            })
                            .context(RepositoryError::Operation("opening history repository"))?;
                        history_session = history_session.wrapping_add(1);
                        history = Some(HistoryTraversal::new(
                            repository,
                            generation,
                            history_session,
                        )?);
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
            #[cfg(feature = "grit-read")]
            Command::Revert(command) => {
                Completion::Revert(revert.handle(repo, command, &mut |bytes| {
                    let _ = completions.send(Completion::OperationOutput(bytes));
                }))
            }
            #[cfg(not(feature = "grit-read"))]
            Command::PrepareRevert { id } => Completion::RevertPrepared {
                result: prepare_revert(&legacy_repo_path(repo), &id)
                    .context(RepositoryError::Operation("preparing revert"))
                    .attach_with(|| id.clone()),
            },
            Command::PrepareReword { id, message } => {
                pending_reword = None;
                #[cfg(feature = "grit-read")]
                let prepared = PendingReword::prepare(repo, id, message);
                #[cfg(not(feature = "grit-read"))]
                let prepared = PendingReword::prepare(&legacy_repo_path(repo), id, message);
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
                #[cfg(feature = "grit-read")]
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
                #[cfg(feature = "grit-read")]
                let result = commit_diff::load(repo, &id, &path);
                #[cfg(not(feature = "grit-read"))]
                let result = git2::Oid::from_str(&id)
                    .context(RepositoryError::Operation("reading commit id"))
                    .and_then(|oid| {
                        sync::get_diff_commit(
                            &legacy_repo_path(repo),
                            CommitId::new(oid),
                            path.clone(),
                            None,
                        )
                        .map(FileDiff::from)
                        .context(RepositoryError::Operation("loading commit diff"))
                    });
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
                    #[cfg(feature = "grit-read")]
                    stage_snapshot,
                    #[cfg(feature = "grit-read")]
                    discard_snapshot,
                }) => {
                    if completions
                        .send(Completion::Diff {
                            generation,
                            key: key.clone(),
                            diff: diff.clone(),
                            #[cfg(feature = "grit-read")]
                            stage_snapshot,
                            #[cfg(feature = "grit-read")]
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
                #[cfg(feature = "grit-read")]
                let result = if let CommitKind::PreparedRevert { operation, editor } = kind {
                    revert
                        .submit(repo, operation, editor, &message, &mut |bytes| {
                            let _ = completions.send(Completion::OperationOutput(bytes));
                        })
                        .map(|warning| {
                            if let Some(warning) = warning {
                                let _ = completions
                                    .send(Completion::Revert(RevertEvent::Warning(warning)));
                            }
                        })
                } else if revert.active() {
                    Err(Report::new(RepositoryError::Operation(
                        "finish or abort the active revert before committing",
                    )))
                } else {
                    commit(repo, kind, &message, Some(completions))
                };
                #[cfg(not(feature = "grit-read"))]
                let result = commit(repo, kind, &message, Some(completions));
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
                #[cfg(feature = "grit-read")]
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
                #[cfg(feature = "grit-read")]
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
                #[cfg(not(feature = "grit-read"))]
                let _ = generation;
                Completion::Mutation {
                    result: mutate(
                        repo,
                        mutation,
                        #[cfg(feature = "grit-read")]
                        status_targets.as_ref().map(|targets| (generation, targets)),
                    ),
                    reworded: None,
                }
            }
            #[cfg(feature = "grit-read")]
            Command::PrepareCommit { .. } if revert.active() => {
                Completion::PrepareCommitFailed(Report::new(RepositoryError::Operation(
                    "finish or abort the active revert before committing",
                )))
            }
            Command::PrepareCommit { amend } => prepare_commit(repo, amend, completions),
            #[cfg(feature = "grit-read")]
            Command::PreparePush => Completion::PushPrepared(push.prepare(repo, revert.active())),
            #[cfg(feature = "grit-read")]
            Command::ApplyPush(token) => {
                Completion::PushFinished(push.apply(repo, token, revert.active(), completions))
            }
            #[cfg(feature = "grit-read")]
            Command::DiscardPush(token) => {
                push.discard(token);
                continue;
            }
            #[cfg(feature = "grit-read")]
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

fn submit_highlight(
    sender: &Sender<HighlightJob>,
    receiver: &Receiver<HighlightJob>,
    job: HighlightJob,
) {
    if let Err(TrySendError::Full(job)) = sender.try_send(job) {
        let _ = receiver.try_recv();
        let _ = sender.try_send(job);
    }
}

fn run_highlighter(
    jobs: &Receiver<HighlightJob>,
    completions: &Sender<Completion>,
    stopping: &AtomicBool,
) {
    let highlighter = SyntaxHighlighter::discover().ok();
    let mut cache = HashMap::new();
    while let Ok(job) = jobs.recv() {
        if stopping.load(Ordering::Acquire) {
            break;
        }
        let syntax = highlight_diff(&job.path, &job.diff, highlighter.as_ref(), &mut cache);
        if completions
            .send(Completion::DiffSyntax {
                target: job.target,
                syntax,
            })
            .is_err()
        {
            break;
        }
    }
}

fn refresh(
    repo: &Path,
    generation: u64,
    #[cfg(feature = "grit-read")] status_targets: &mut Option<status::StatusTargets>,
    #[cfg(feature = "grit-read")] revert: &mut revert::RevertWorker,
) -> Completion {
    #[cfg(feature = "grit-read")]
    let result = {
        *status_targets = None;
        status::status(repo, generation, revert).map(|(completion, targets)| {
            *status_targets = Some(targets);
            completion
        })
    };
    #[cfg(not(feature = "grit-read"))]
    let result = legacy_status(&legacy_repo_path(repo), generation);
    result
        .attach_with(|| repo.display().to_string())
        .unwrap_or_else(|error| Completion::RefreshFailed { generation, error })
}

#[cfg(not(feature = "grit-read"))]
fn legacy_status(repo: &RepoPath, generation: u64) -> RepositoryResult<Completion> {
    let unstaged = sync::get_status(repo, StatusType::WorkingDir, None)
        .context(RepositoryError::Operation("reading working tree status"))?;
    let staged = sync::get_status(repo, StatusType::Stage, None)
        .context(RepositoryError::Operation("reading index status"))?;
    let renames = renamed_paths(repo).context(RepositoryError::Operation("reading renames"))?;
    Ok(Completion::Status {
        generation,
        unstaged: unstaged.into_iter().map(StatusItem::from).collect(),
        staged: staged.into_iter().map(StatusItem::from).collect(),
        renames,
        skipped_clean_filters: 0,
    })
}

#[cfg(not(feature = "grit-read"))]
fn renamed_paths(repo: &RepoPath) -> Result<Vec<(String, String)>, git2::Error> {
    let repository = git2::Repository::discover(repo.gitpath())?;
    let index = repository.index()?;
    let head_tree = repository
        .head()
        .ok()
        .and_then(|head| head.peel_to_tree().ok());
    let mut diffs = vec![repository.diff_tree_to_index(head_tree.as_ref(), Some(&index), None)?];
    diffs.push(repository.diff_index_to_workdir(Some(&index), None)?);
    let mut renames = Vec::new();
    for mut diff in diffs {
        diff.find_similar(None)?;
        for delta in diff
            .deltas()
            .filter(|delta| delta.status() == git2::Delta::Renamed)
        {
            let (Some(old), Some(new)) = (delta.old_file().path(), delta.new_file().path()) else {
                continue;
            };
            renames.push((
                old.to_string_lossy().into_owned(),
                new.to_string_lossy().into_owned(),
            ));
        }
    }
    renames.sort();
    renames.dedup();
    Ok(renames)
}

#[cfg(not(feature = "grit-read"))]
struct HistoryTraversal<'repo> {
    repository: &'repo git2::Repository,
    walk: git2::Revwalk<'repo>,
    decorations: HashMap<git2::Oid, Vec<String>>,
    generation: u64,
    session: u64,
    offset: usize,
    pending: Vec<git2::Oid>,
    exhausted: bool,
    finished: bool,
}

#[cfg(not(feature = "grit-read"))]
impl<'repo> HistoryTraversal<'repo> {
    fn new(
        repository: &'repo git2::Repository,
        generation: u64,
        session: u64,
    ) -> RepositoryResult<Self> {
        let mut decorations = HashMap::<git2::Oid, Vec<String>>::new();
        let mut tips = Vec::new();
        let references = repository
            .references()
            .context(RepositoryError::Operation("listing history references"))?;
        for reference in references {
            let reference =
                reference.context(RepositoryError::Operation("reading history reference"))?;
            let Ok(name) = reference.name() else { continue };
            if !name.starts_with("refs/heads/")
                && !name.starts_with("refs/remotes/")
                && !name.starts_with("refs/tags/")
            {
                continue;
            }
            let Ok(commit) = reference.peel_to_commit() else {
                continue;
            };
            let target = commit.id();
            tips.push(target);
            if let Ok(name) = reference.shorthand() {
                decorations.entry(target).or_default().push(name.to_owned());
            }
        }
        if let Ok(commit) = repository.head().and_then(|head| head.peel_to_commit())
            && !tips.contains(&commit.id())
        {
            tips.push(commit.id());
        }
        tips.sort_unstable();
        tips.dedup();
        let mut walk = repository
            .revwalk()
            .context(RepositoryError::Operation("starting history traversal"))?;
        walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)
            .context(RepositoryError::Operation("setting history order"))?;
        for target in tips {
            walk.push(target)
                .context(RepositoryError::Operation("adding history tip"))
                .attach_with(|| target.to_string())?;
        }
        Ok(Self {
            repository,
            walk,
            decorations,
            generation,
            session,
            offset: 0,
            pending: Vec::with_capacity(HISTORY_PAGE_SIZE + 1),
            exhausted: false,
            finished: false,
        })
    }

    fn page(
        &mut self,
        generation: u64,
        cursor: Option<HistoryCursor>,
    ) -> RepositoryResult<HistoryPage> {
        let expected = (self.offset > 0).then_some(HistoryCursor {
            session: self.session,
            offset: self.offset,
        });
        if generation != self.generation || cursor != expected || self.finished {
            return Err(Report::new(RepositoryError::ExpiredCursor));
        }
        // Retain IDs until hydration succeeds, so retrying never skips a commit.
        while self.pending.len() <= HISTORY_PAGE_SIZE && !self.exhausted {
            match self.walk.next() {
                Some(Ok(id)) => self.pending.push(id),
                Some(Err(error)) => {
                    self.finished = true;
                    return Err(error).context(RepositoryError::Operation("walking history"));
                }
                None => self.exhausted = true,
            }
        }
        let repository = self.repository;
        let mut entries = Vec::with_capacity(HISTORY_PAGE_SIZE);
        for &id in self.pending.iter().take(HISTORY_PAGE_SIZE) {
            let commit = repository
                .find_commit(id)
                .context(RepositoryError::Operation("reading history commit"))
                .attach_with(|| id.to_string())?;
            let files = self.changed_files(&commit).attach_with(|| id.to_string())?;
            let author = commit.author();
            entries.push(HistoryEntry {
                id: commit.id().to_string(),
                parents: commit.parent_ids().map(|id| id.to_string()).collect(),
                subject: commit
                    .summary()
                    .ok()
                    .flatten()
                    .unwrap_or("<no subject>")
                    .to_owned(),
                message: commit.message().ok().unwrap_or_default().trim().to_owned(),
                author: author.name().unwrap_or("<unknown>").to_owned(),
                email: author.email().unwrap_or("<unknown>").to_owned(),
                time: commit.time().seconds(),
                time_offset_minutes: commit.time().offset_minutes(),
                decorations: self
                    .decorations
                    .get(&commit.id())
                    .cloned()
                    .unwrap_or_default(),
                files,
            });
        }
        self.offset += entries.len();
        drop(self.pending.drain(..entries.len()));
        self.finished = self.exhausted && self.pending.is_empty();
        Ok(HistoryPage {
            entries,
            next: (!self.finished).then_some(HistoryCursor {
                session: self.session,
                offset: self.offset,
            }),
        })
    }

    fn changed_files(&self, commit: &git2::Commit<'_>) -> RepositoryResult<Vec<HistoryFile>> {
        let parent_tree = commit.parent(0).ok().and_then(|parent| parent.tree().ok());
        let tree = commit
            .tree()
            .context(RepositoryError::Operation("reading history tree"))?;
        let diff = self
            .repository
            .diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)
            .context(RepositoryError::Operation("listing changed history files"))?;
        Ok(diff
            .deltas()
            .filter_map(|delta| {
                let path = delta
                    .new_file()
                    .path()
                    .or_else(|| delta.old_file().path())?;
                let status = match delta.status() {
                    git2::Delta::Added => 'A',
                    git2::Delta::Deleted => 'D',
                    git2::Delta::Renamed => 'R',
                    _ => 'M',
                };
                Some(HistoryFile {
                    path: path.to_string_lossy().into_owned(),
                    status,
                })
            })
            .collect())
    }
}

#[cfg(not(feature = "grit-read"))]
fn search_history(path: &Path, generation: u64, query: String) -> Completion {
    let result = (|| {
        let repository = git2::Repository::discover(path)?;
        let needle = query.to_lowercase();
        let mut decorations = HashMap::<git2::Oid, Vec<String>>::new();
        let mut walk = repository.revwalk()?;
        walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)?;
        for reference in repository.references()? {
            let reference = reference?;
            let Ok(name) = reference.name() else { continue };
            if !name.starts_with("refs/heads/")
                && !name.starts_with("refs/remotes/")
                && !name.starts_with("refs/tags/")
            {
                continue;
            }
            let Ok(commit) = reference.peel_to_commit() else {
                continue;
            };
            walk.push(commit.id())?;
            if let Ok(name) = reference.shorthand() {
                decorations
                    .entry(commit.id())
                    .or_default()
                    .push(name.to_owned());
            }
        }
        let mut ids = Vec::new();
        for id in walk {
            let id = id?;
            let commit = repository.find_commit(id)?;
            let author = commit.author();
            let haystack = format!(
                "{}\n{}\n{}\n{}\n{}\n{}",
                id,
                &id.to_string()[..8],
                commit.summary().ok().flatten().unwrap_or_default(),
                author.name().unwrap_or_default(),
                author.email().unwrap_or_default(),
                decorations
                    .get(&id)
                    .map(|items| items.join(" "))
                    .unwrap_or_default(),
            )
            .to_lowercase();
            if haystack.contains(&needle) {
                ids.push(id.to_string());
            }
        }
        Ok::<_, git2::Error>(ids)
    })();
    Completion::HistorySearch {
        generation,
        query,
        ids: result.context(RepositoryError::Operation("searching history")),
    }
}

fn load_branches(repo: &Path, generation: u64) -> Completion {
    #[cfg(feature = "grit-read")]
    let entries = branch_edit::list(repo).attach_with(|| repo.display().to_string());
    #[cfg(not(feature = "grit-read"))]
    let entries = (|| {
        let repo = &legacy_repo_path(repo);
        let mut entries = Vec::new();
        for local in [true, false] {
            for branch in sync::get_branches_info(repo, local)? {
                let is_head = branch
                    .local_details()
                    .is_some_and(|details| details.is_head);
                let upstream = branch.local_details().and_then(|details| {
                    details
                        .upstream
                        .as_ref()
                        .map(|upstream| upstream.reference.clone())
                });
                entries.push(BranchEntry {
                    name: branch.name,
                    reference: branch.reference,
                    id: branch.top_commit.to_string(),
                    subject: branch.top_commit_message,
                    is_local: local,
                    is_head,
                    upstream,
                });
            }
        }
        Ok::<_, asyncgit::Error>(entries)
    })()
    .context(RepositoryError::Operation("loading branches"));
    Completion::Branches {
        generation,
        entries,
    }
}

#[cfg(not(feature = "grit-read"))]
fn prepare_revert(repo: &RepoPath, id: &str) -> asyncgit::Result<String> {
    let repository = git2::Repository::discover(repo.gitpath())?;
    if !repository
        .statuses(Some(git2::StatusOptions::new().include_untracked(true)))?
        .is_empty()
    {
        return Err(asyncgit::Error::Generic(
            "commit revert requires a clean index and worktree".into(),
        ));
    }
    if sync::repo_state(repo)? != sync::RepoState::Clean {
        return Err(asyncgit::Error::Generic(
            "finish the current repository operation before reverting".into(),
        ));
    }
    let id = git2::Oid::from_str(id)?;
    let commit = repository.find_commit(id)?;
    if commit.parent_count() > 1 {
        return Err(asyncgit::Error::Generic(
            "reverting merge commits requires mainline selection".into(),
        ));
    }
    let subject = commit.summary().ok().flatten().unwrap_or("<no subject>");
    sync::revert_commit(repo, CommitId::new(id))?;
    if repository.index()?.has_conflicts() {
        return Err(asyncgit::Error::Generic(
            "revert has conflicts; resolve them, then continue or abort the revert".into(),
        ));
    }
    Ok(format!("Revert \"{subject}\"\n\nThis reverts commit {id}."))
}

struct StatusDiff {
    diff: FileDiff,
    #[cfg(feature = "grit-read")]
    stage_snapshot: Option<StageSnapshot>,
    #[cfg(feature = "grit-read")]
    discard_snapshot: Option<Arc<DiscardDiffSnapshot>>,
}

fn load_diff(repo: &Path, key: &DiffKey) -> RepositoryResult<StatusDiff> {
    #[cfg(feature = "grit-read")]
    let result = if key.staged {
        commit_diff::staged(repo, &key.path).map(|diff| StatusDiff {
            diff,
            stage_snapshot: None,
            discard_snapshot: None,
        })
    } else {
        status::worktree_diff::load(repo, &key.path)
    };
    #[cfg(not(feature = "grit-read"))]
    let result = sync::get_diff(
        &legacy_repo_path(repo),
        key.path.as_bytes(),
        key.staged,
        None,
    )
    .map(|diff| StatusDiff { diff: diff.into() })
    .context(RepositoryError::Operation("diff failed"));
    result.attach_with(|| key.path.clone())
}

fn highlight_diff(
    path: &str,
    diff: &FileDiff,
    highlighter: Option<&SyntaxHighlighter>,
    cache: &mut HashMap<u64, Vec<Vec<StyledSpan>>>,
) -> Vec<Vec<StyledSpan>> {
    let source = diff
        .hunks
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .map(|line| line.content.as_ref())
        .collect::<Vec<_>>()
        .join("\n");
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    source.hash(&mut hasher);
    let key = hasher.finish();
    if let Some(cached) = cache.get(&key) {
        return cached.clone();
    }
    let syntax = highlighter
        .and_then(|highlighter| {
            highlighter
                .highlight_file(Path::new(path), &source)
                .ok()
                .flatten()
        })
        .unwrap_or_else(|| vec![Vec::new(); source.lines().count().max(1)]);
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(key, syntax.clone());
    syntax
}

fn mutate(
    repo: &Path,
    mutation: Mutation,
    #[cfg(feature = "grit-read")] status_targets: Option<(u64, &status::StatusTargets)>,
) -> RepositoryResult<()> {
    #[cfg(feature = "grit-read")]
    if let Some((path, action)) = status::index_file_action(&mutation) {
        let (generation, targets) = status_targets.ok_or_else(|| {
            Report::<RepositoryError>::new(RepositoryError::StatusSelectionChanged)
                .attach(path.to_owned())
        })?;
        return targets.index.apply(repo, generation, path, action);
    }
    let at = |result: asyncgit::Result<()>, operation, target| {
        result
            .context(RepositoryError::Operation(operation))
            .attach_with(|| target)
    };
    match mutation {
        Mutation::StageFile { path, status } => {
            let result = if status == StatusItemType::Deleted {
                sync::stage_addremoved(&legacy_repo_path(repo), Path::new(&path))
            } else {
                sync::stage_add_file(&legacy_repo_path(repo), Path::new(&path))
            };
            at(result, "staging file", path)
        }
        Mutation::UnstageFile { path } => at(
            sync::reset_stage(&legacy_repo_path(repo), &path),
            "unstaging path",
            path,
        ),
        #[cfg(not(feature = "grit-read"))]
        Mutation::UnstageBulk(scope) => {
            let pathspec = scope.legacy_pathspec();
            at(
                sync::reset_stage(&legacy_repo_path(repo), pathspec),
                "unstaging path",
                pathspec.to_owned(),
            )
        }
        #[cfg(feature = "grit-read")]
        Mutation::UnstageBulk(scope) => {
            let (generation, targets) = status_targets.ok_or_else(|| {
                Report::<RepositoryError>::new(RepositoryError::StatusSelectionChanged)
                    .attach(scope.label().to_owned())
            })?;
            targets.index.unstage_bulk(repo, generation, &scope)
        }
        #[cfg(not(feature = "grit-read"))]
        Mutation::StageBulk(scope) => {
            let pathspec = scope.legacy_pathspec();
            at(
                sync::stage_add_all(&legacy_repo_path(repo), pathspec, None),
                "staging paths",
                pathspec.to_owned(),
            )
        }
        #[cfg(feature = "grit-read")]
        Mutation::StageBulk(scope) => {
            let (generation, targets) = status_targets.ok_or_else(|| {
                Report::<RepositoryError>::new(RepositoryError::StatusSelectionChanged)
                    .attach(scope.label().to_owned())
            })?;
            targets.stage.apply(repo, generation, &scope)
        }
        #[cfg(not(feature = "grit-read"))]
        Mutation::StageHunk { key, hash, .. } => at(
            sync::stage_hunk(&legacy_repo_path(repo), &key.path, hash, None),
            "staging hunk",
            key.path,
        ),
        #[cfg(not(feature = "grit-read"))]
        Mutation::UnstageHunk { key, hash, .. } => at(
            sync::unstage_hunk(&legacy_repo_path(repo), &key.path, hash, None).map(|_| ()),
            "unstaging hunk",
            key.path,
        ),
        #[cfg(not(feature = "grit-read"))]
        Mutation::StageLine { key, line, .. } => at(
            sync::stage_lines(&legacy_repo_path(repo), &key.path, false, &[line.into()]),
            "staging line",
            key.path,
        ),
        #[cfg(not(feature = "grit-read"))]
        Mutation::UnstageLine { key, line, .. } => at(
            sync::stage_lines(&legacy_repo_path(repo), &key.path, true, &[line.into()]),
            "unstaging line",
            key.path,
        ),
        #[cfg(feature = "grit-read")]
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
        #[cfg(not(feature = "grit-read"))]
        Mutation::RevertFile { path } => at(
            sync::reset_workdir(&legacy_repo_path(repo), &path),
            "discarding file changes",
            path,
        ),
        #[cfg(feature = "grit-read")]
        Mutation::RevertFile { path, .. } => Err(Report::<RepositoryError>::new(
            RepositoryError::StatusSelectionChanged,
        )
        .attach(path)),
        #[cfg(feature = "grit-read")]
        Mutation::RevertHunk { key, .. } | Mutation::RevertLine { key, .. } => {
            Err(
                Report::<RepositoryError>::new(RepositoryError::StatusSelectionChanged)
                    .attach(key.path),
            )
        }
        #[cfg(not(feature = "grit-read"))]
        Mutation::RevertHunk { key, hash, .. } => at(
            sync::reset_hunk(&legacy_repo_path(repo), &key.path, hash, None),
            "discarding hunk",
            key.path,
        ),
        #[cfg(not(feature = "grit-read"))]
        Mutation::RevertLine { key, line, .. } => at(
            sync::discard_lines(&legacy_repo_path(repo), &key.path, &[line.into()]),
            "discarding line",
            key.path,
        ),
        Mutation::Commit { kind, message } => commit(repo, kind, &message, None),
        #[cfg(feature = "grit-read")]
        Mutation::CheckoutBranch { selection } => branch_edit::checkout(repo, &selection),
        #[cfg(not(feature = "grit-read"))]
        Mutation::CheckoutBranch { selection } => {
            sync::checkout_branch(&legacy_repo_path(repo), &selection.name)
                .context(RepositoryError::Operation("checking out branch"))
                .attach_with(|| {
                    format!(
                        "{} (picker tip {})",
                        selection.reference, selection.observed_tip
                    )
                })
        }
        #[cfg(feature = "grit-read")]
        Mutation::CreateBranch {
            name,
            target,
            checkout,
            upstream,
        } => branch_edit::create(repo, &name, &target, upstream.as_deref(), checkout),
        #[cfg(not(feature = "grit-read"))]
        Mutation::CreateBranch {
            name,
            target,
            checkout,
            upstream,
        } => create_branch(
            &legacy_repo_path(repo),
            &name,
            &target,
            checkout,
            upstream.as_deref(),
        )
        .context(RepositoryError::Operation("creating branch"))
        .attach_with(|| format!("{name} at {target}")),
        #[cfg(feature = "grit-read")]
        Mutation::RenameBranch { reference, name } => branch_edit::rename(repo, &reference, &name),
        #[cfg(not(feature = "grit-read"))]
        Mutation::RenameBranch { reference, name } => at(
            rename_branch(&legacy_repo_path(repo), &reference, &name),
            "renaming branch",
            reference,
        ),
        #[cfg(feature = "grit-read")]
        Mutation::DeleteBranch { reference } => branch_edit::delete(repo, &reference),
        #[cfg(not(feature = "grit-read"))]
        Mutation::DeleteBranch { reference } => at(
            delete_branch(&legacy_repo_path(repo), &reference),
            "deleting branch",
            reference,
        ),
        #[cfg(feature = "grit-read")]
        Mutation::SoftReset {
            target,
            branch,
            observed_tip,
        } => branch_edit::soft_reset(repo, &branch, &observed_tip, &target),
        #[cfg(not(feature = "grit-read"))]
        Mutation::SoftReset { target } => at(
            legacy_reset(&legacy_repo_path(repo), &target, git2::ResetType::Soft),
            "resetting to commit",
            target,
        ),
        #[cfg(feature = "grit-read")]
        Mutation::MixedReset {
            target,
            branch,
            observed_tip,
        } => branch_edit::mixed_reset(repo, &branch, &observed_tip, &target),
        #[cfg(not(feature = "grit-read"))]
        Mutation::MixedReset { target } => at(
            legacy_reset(&legacy_repo_path(repo), &target, git2::ResetType::Mixed),
            "resetting to commit",
            target,
        ),
        #[cfg(not(feature = "grit-read"))]
        Mutation::AbortRevert => abort_revert(&legacy_repo_path(repo))
            .context(RepositoryError::Operation("aborting revert")),
    }
}

#[cfg(not(feature = "grit-read"))]
fn create_branch(
    repo: &RepoPath,
    name: &str,
    target: &str,
    checkout: bool,
    upstream: Option<&str>,
) -> asyncgit::Result<()> {
    if !sync::validate_branch_name(name)? {
        return Err(asyncgit::Error::Generic("invalid branch name".into()));
    }
    let repository = git2::Repository::discover(repo.gitpath())?;
    let upstream = upstream
        .map(|reference| {
            let reference = repository.find_reference(reference)?;
            if !reference.is_remote() {
                return Err(asyncgit::Error::Generic(
                    "tracking requires a remote branch".into(),
                ));
            }
            reference.shorthand().map(str::to_owned).map_err(Into::into)
        })
        .transpose()?;
    let commit = repository.find_commit(git2::Oid::from_str(target)?)?;
    let mut branch = repository.branch(name, &commit, false)?;
    if let Some(upstream) = &upstream {
        branch.set_upstream(Some(upstream)).map_err(|error| {
            asyncgit::Error::Generic(format!(
                "branch created, but setting upstream failed: {error}"
            ))
        })?;
    }
    if checkout {
        sync::checkout_branch(repo, name).map_err(|error| {
            asyncgit::Error::Generic(format!("branch created, but checkout failed: {error}"))
        })?;
    }
    Ok(())
}

#[cfg(not(feature = "grit-read"))]
fn rename_branch(repo: &RepoPath, reference: &str, name: &str) -> asyncgit::Result<()> {
    if !sync::validate_branch_name(name)? {
        return Err(asyncgit::Error::Generic("invalid branch name".into()));
    }
    let repository = git2::Repository::discover(repo.gitpath())?;
    if repository
        .find_branch(name, git2::BranchType::Local)
        .is_ok()
    {
        return Err(asyncgit::Error::Generic(
            "a local branch with that name already exists".into(),
        ));
    }
    sync::rename_branch(repo, reference, name)
}

#[cfg(not(feature = "grit-read"))]
fn delete_branch(repo: &RepoPath, reference: &str) -> asyncgit::Result<()> {
    let repository = git2::Repository::discover(repo.gitpath())?;
    let branch = git2::Branch::wrap(repository.find_reference(reference)?);
    if branch.is_head() {
        return Err(asyncgit::Error::Generic(
            "cannot delete the checked-out branch".into(),
        ));
    }
    let tip = branch.get().peel_to_commit()?.id();
    let target = branch
        .upstream()
        .ok()
        .and_then(|upstream| upstream.get().peel_to_commit().ok())
        .map(|commit| commit.id())
        .or_else(|| {
            repository
                .head()
                .ok()
                .and_then(|head| head.peel_to_commit().ok())
                .map(|commit| commit.id())
        })
        .ok_or_else(|| {
            asyncgit::Error::Generic("cannot determine the safe-delete merge target".into())
        })?;
    if !repository.graph_descendant_of(target, tip)? && target != tip {
        return Err(asyncgit::Error::Generic(
            "branch is not fully merged into its upstream or HEAD".into(),
        ));
    }
    sync::delete_branch(repo, reference)
}

#[cfg(not(feature = "grit-read"))]
fn legacy_reset(repo: &RepoPath, target: &str, mode: git2::ResetType) -> asyncgit::Result<()> {
    if sync::repo_state(repo)? != sync::RepoState::Clean {
        return Err(asyncgit::Error::Generic(
            "finish the current repository operation before resetting".into(),
        ));
    }
    let repository = git2::Repository::discover(repo.gitpath())?;
    let head = repository.head()?;
    if !head.is_branch() {
        return Err(asyncgit::Error::Generic(
            "reset requires an attached local branch".into(),
        ));
    }
    let head_id = head.peel_to_commit()?.id();
    let target = git2::Oid::from_str(target)?;
    if target == head_id || !repository.graph_descendant_of(head_id, target)? {
        return Err(asyncgit::Error::Generic(
            "reset target must be an earlier commit on the current branch".into(),
        ));
    }
    sync::reset_repo(repo, CommitId::new(target), mode)
}

#[cfg(not(feature = "grit-read"))]
fn abort_revert(repo: &RepoPath) -> asyncgit::Result<()> {
    let repository = git2::Repository::discover(repo.gitpath())?;
    if !matches!(
        repository.state(),
        git2::RepositoryState::Revert | git2::RepositoryState::RevertSequence
    ) {
        return Err(asyncgit::Error::Generic(
            "there is no active revert to abort".into(),
        ));
    }
    let head = repository.head()?.peel_to_commit()?;
    repository.reset(head.as_object(), git2::ResetType::Hard, None)?;
    repository.cleanup_state()?;
    Ok(())
}

fn prepare_commit(repo: &Path, amend: bool, completions: &Sender<Completion>) -> Completion {
    #[cfg(feature = "grit-read")]
    let result = commit::prepare(repo, amend, &mut |bytes| {
        let _ = completions.send(Completion::OperationOutput(bytes));
    })
    .map(|prepared| {
        let kind = prepared
            .expected_amend
            .map_or(CommitKind::Normal, CommitKind::Amend);
        (kind, prepared.message, prepared.warning)
    });
    #[cfg(not(feature = "grit-read"))]
    let result = (|| {
        let repo = &legacy_repo_path(repo);
        let (kind, mut message, source) = if amend {
            let id = sync::get_head(repo)?;
            let message = sync::get_commit_details(repo, id)?
                .message
                .unwrap_or_default()
                .combine();
            (
                CommitKind::Amend(id),
                message,
                PrepareCommitMsgSource::Commit(id.into()),
            )
        } else {
            (
                CommitKind::Normal,
                String::new(),
                PrepareCommitMsgSource::Message,
            )
        };
        let mut event = |event| send_hook_event(completions, event);
        let warning =
            match sync::hooks_prepare_commit_msg_streaming(repo, source, &mut message, &mut event)?
            {
                HookResult::Ok => None,
                HookResult::NotOk(output) => Some(format!("prepare-commit-msg: {output}")),
            };
        Ok::<_, asyncgit::Error>((kind, message, warning))
    })();
    match result.context(RepositoryError::Operation("opening commit editor failed")) {
        Ok((kind, message, warning)) => Completion::PreparedCommit {
            kind,
            message,
            warning,
        },
        Err(error) => Completion::PrepareCommitFailed(error),
    }
}

fn operate(repo: &Path, kind: OperationKind, completions: &Sender<Completion>) {
    let _ = completions.send(Completion::OperationOutput(
        format!("{} started\n", kind.label()).into_bytes(),
    ));
    let result =
        match kind {
            OperationKind::Commit => Err(Report::new(RepositoryError::Operation(
                "commit requires a message",
            ))),
            #[cfg(feature = "grit-read")]
            OperationKind::Fetch => remote::fetch::run(repo, completions),
            #[cfg(not(feature = "grit-read"))]
            OperationKind::Fetch => fetch(&legacy_repo_path(repo), completions)
                .context(RepositoryError::Operation("fetch")),
            #[cfg(not(feature = "grit-read"))]
            OperationKind::Push => push(&legacy_repo_path(repo), completions)
                .context(RepositoryError::Operation("push")),
            #[cfg(feature = "grit-read")]
            OperationKind::Push => Err(Report::new(RepositoryError::Operation(
                "push requires an approved target",
            ))),
        };
    let _ = completions.send(Completion::OperationFinished { kind, result });
}

#[cfg(not(feature = "grit-read"))]
fn fetch(repo: &RepoPath, completions: &Sender<Completion>) -> asyncgit::Result<()> {
    let remote = sync::get_default_remote_for_fetch(repo)?;
    let _ = completions.send(Completion::OperationOutput(
        format!("fetching {remote}\n").into_bytes(),
    ));
    let credential = credentials(repo, false)?;
    sync::remotes::fetch_all(repo, &credential, &None)
}

#[cfg(not(feature = "grit-read"))]
fn push(repo: &RepoPath, completions: &Sender<Completion>) -> asyncgit::Result<()> {
    use asyncgit::sync::remotes::push::{ProgressNotification, push_raw};

    let head = sync::get_head_tuple(repo)?;
    let branch = head.name.strip_prefix("refs/heads/").unwrap_or(&head.name);
    let remote = match sync::get_branch_remote(repo, branch)? {
        Some(remote) => remote,
        None => sync::get_default_remote_for_push(repo)?,
    };
    let credential = credentials(repo, true)?;
    let _ = completions.send(Completion::OperationOutput(
        format!("running pre-push for {remote}/{branch}\n").into_bytes(),
    ));
    let mut hook_event = |event| send_hook_event(completions, event);
    if let HookResult::NotOk(output) = sync::hooks_pre_push_streaming(
        repo,
        &remote,
        &sync::PrePushTarget::Branch {
            branch,
            delete: false,
        },
        credential.clone(),
        &mut hook_event,
    )? {
        return Err(asyncgit::Error::Generic(format!("pre-push: {output}")));
    }

    let (progress_tx, progress_rx) = crossbeam_channel::unbounded();
    let output = completions.clone();
    let progress_thread = thread::spawn(move || {
        while let Ok(progress) = progress_rx.recv() {
            if progress == ProgressNotification::Done {
                break;
            }
            let _ = output.send(Completion::OperationOutput(
                format!("{progress:?}\n").into_bytes(),
            ));
        }
    });
    let result = push_raw(
        repo,
        &remote,
        branch,
        false,
        false,
        credential,
        Some(progress_tx.clone()),
    );
    let _ = progress_tx.send(ProgressNotification::Done);
    drop(progress_tx);
    let _ = progress_thread.join();
    result
}

#[cfg(not(feature = "grit-read"))]
fn credentials(
    repo: &RepoPath,
    push: bool,
) -> asyncgit::Result<Option<asyncgit::sync::cred::BasicAuthCredential>> {
    let needed = if push {
        asyncgit::sync::cred::need_username_password_for_push(repo)?
    } else {
        asyncgit::sync::cred::need_username_password_for_fetch(repo)?
    };
    if !needed {
        return Ok(None);
    }
    let credential = if push {
        asyncgit::sync::cred::extract_username_password_for_push(repo)?
    } else {
        asyncgit::sync::cred::extract_username_password_for_fetch(repo)?
    };
    if !credential.is_complete() {
        return Err(asyncgit::Error::Generic(
            "credential helper did not provide complete HTTPS credentials".into(),
        ));
    }
    Ok(Some(credential))
}

#[cfg(not(feature = "grit-read"))]
fn send_hook_event(completions: &Sender<Completion>, event: sync::HookEvent) {
    let output = match event {
        sync::HookEvent::Started { hook } => format!("hook {hook} started\n").into_bytes(),
        sync::HookEvent::Output { bytes, .. } => bytes,
        sync::HookEvent::Finished { hook, code } => {
            format!("hook {hook} finished ({code})\n").into_bytes()
        }
    };
    let _ = completions.send(Completion::OperationOutput(output));
}

#[cfg(feature = "grit-read")]
fn commit(
    repo: &Path,
    kind: CommitKind,
    message: &str,
    completions: Option<&Sender<Completion>>,
) -> RepositoryResult<()> {
    let expected_amend = match kind {
        CommitKind::Normal => None,
        CommitKind::Amend(approved) => Some(approved),
        CommitKind::PreparedRevert { .. } => {
            return Err(Report::new(RepositoryError::Operation(
                "revert requires its repository worker",
            )));
        }
    };
    commit::submit(repo, expected_amend, message, &mut |bytes| {
        if let Some(completions) = completions {
            let _ = completions.send(Completion::OperationOutput(bytes));
        }
    })
    .context(RepositoryError::Operation("committing changes"))
}

#[cfg(not(feature = "grit-read"))]
fn commit(
    repo: &Path,
    kind: CommitKind,
    message: &str,
    completions: Option<&Sender<Completion>>,
) -> RepositoryResult<()> {
    let repo = &legacy_repo_path(repo);
    commit_with_legacy_hooks(repo, message, completions, |message| match kind {
        CommitKind::Normal => sync::commit(repo, message),
        CommitKind::Amend(id) => sync::amend(repo, id, message),
        CommitKind::Revert => sync::commit_revert(repo, message),
    })
    .context(RepositoryError::Operation("committing changes"))
}

#[cfg(not(feature = "grit-read"))]
fn commit_with_legacy_hooks(
    repo: &RepoPath,
    message: &str,
    completions: Option<&Sender<Completion>>,
    publish: impl FnOnce(&str) -> asyncgit::Result<CommitId>,
) -> asyncgit::Result<()> {
    let mut event = |event| {
        if let Some(completions) = completions {
            send_hook_event(completions, event);
        }
    };
    if let HookResult::NotOk(output) = sync::hooks_pre_commit_streaming(repo, &mut event)? {
        return Err(asyncgit::Error::Generic(format!("pre-commit: {output}")));
    }
    let mut message = sync::commit::commit_message_prettify(repo, message.to_owned())?;
    if let HookResult::NotOk(output) =
        sync::hooks_commit_msg_streaming(repo, &mut message, &mut event)?
    {
        return Err(asyncgit::Error::Generic(format!("commit-msg: {output}")));
    }
    publish(&message)?;
    if let HookResult::NotOk(output) = sync::hooks_post_commit_streaming(repo, &mut event)? {
        return Err(asyncgit::Error::Generic(format!("post-commit: {output}")));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        process::{Command as GitCommand, Stdio},
    };
    use tempfile::TempDir;

    fn git_command(path: &Path) -> GitCommand {
        let mut command = GitCommand::new("git");
        command
            .current_dir(path)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("LC_ALL", "C")
            .stdin(Stdio::null());
        command
    }

    #[track_caller]
    fn git_stdout(command: &mut GitCommand) -> String {
        let output = command.output().expect("run Git fixture command");
        assert!(
            output.status.success(),
            "{command:?} failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("Git fixture output")
    }

    #[track_caller]
    pub(crate) fn git(path: &Path, args: &[&str]) -> String {
        git_stdout(git_command(path).args(args))
    }

    #[track_caller]
    pub(crate) fn init_repo(path: &Path) {
        git(
            path,
            &[
                "init",
                "--initial-branch=main",
                "--object-format=sha1",
                "--template=",
            ],
        );
    }

    #[track_caller]
    pub(crate) fn stage_and_commit(path: &Path, file: &str, message: &str) {
        git(path, &["add", "--", file]);
        git(
            path,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                message,
            ],
        );
    }

    struct Fixture {
        _temp: TempDir,
        path: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().expect("temporary repository");
            let path = temp.path();
            init_repo(path);
            let hooks = path.join(".git/hooks");
            fs::create_dir(&hooks).expect("create hook directory");
            for (key, value) in [
                ("user.name", "Test User"),
                ("user.email", "test@example.com"),
                ("commit.gpgsign", "false"),
                ("core.hooksPath", hooks.to_str().expect("UTF-8 hook path")),
            ] {
                git(path, &["config", "--local", key, value]);
            }
            fs::write(path.join("file.txt"), "one\ntwo\nthree\n").expect("write fixture");
            stage_and_commit(path, "file.txt", "initial");
            Self {
                path: path.to_path_buf(),
                _temp: temp,
            }
        }

        fn write(&self, content: &str) {
            fs::write(self.path.join("file.txt"), content).expect("write worktree file");
        }

        fn diff(&self, staged: bool) -> FileDiff {
            self.status_diff(staged).diff
        }

        fn status_diff(&self, staged: bool) -> StatusDiff {
            load_diff(
                &self.path,
                &DiffKey {
                    path: "file.txt".into(),
                    staged,
                },
            )
            .expect("file diff")
        }

        fn staged_paths(&self) -> String {
            git(
                &self.path,
                &["diff", "--cached", "--name-only", "--no-renames"],
            )
        }

        fn head(&self) -> String {
            git(&self.path, &["rev-parse", "--verify", "HEAD"])
                .trim()
                .to_owned()
        }
    }

    #[cfg(feature = "grit-read")]
    fn mutate(repo: &Path, mutation: Mutation) -> RepositoryResult<()> {
        let (_, targets) = status::status(repo, 0, &mut revert::RevertWorker::default())?;
        super::mutate(repo, mutation, Some((0, &targets)))
    }

    fn changed_line(diff: &FileDiff) -> DiffLinePosition {
        diff.hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .find(|line| matches!(line.line_type, DiffLineType::Add | DiffLineType::Delete))
            .map(|line| line.position)
            .expect("changed diff line")
    }

    fn install_hook(root: &Path, name: &str, body: &str) {
        let path = root.join(".git/hooks").join(name);
        fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).expect("write hook");
        let mut permissions = fs::metadata(&path).expect("hook metadata").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).expect("make hook executable");
    }

    #[track_caller]
    pub(crate) fn history_commit(path: &Path, tree: &str, time: i64, parents: &[&str]) -> String {
        let date = format!("@{time} +0000");
        let mut command = git_command(path);
        command
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit-tree",
                tree,
                "-m",
                &format!("commit {time}"),
            ]);
        for parent in parents {
            command.args(["-p", parent]);
        }
        git_stdout(&mut command).trim().to_owned()
    }

    #[test]
    fn history_pages_are_bounded_duplicate_free_and_topological_across_refs() {
        let temp = tempfile::tempdir().expect("repository directory");
        let path = temp.path();
        init_repo(path);
        let tree = git(path, &["mktree"]);
        let tree = tree.trim();
        let root = history_commit(path, tree, 1, &[]);
        let right = history_commit(path, tree, 2, &[&root]);
        let mut left = Vec::<String>::new();
        for time in 3..(i64::try_from(HISTORY_PAGE_SIZE).unwrap() * 2 + 3) {
            let parent = left.last().unwrap_or(&root);
            left.push(history_commit(path, tree, time, &[parent]));
        }
        let merge = history_commit(path, tree, 1000, &[left.last().unwrap(), &right]);
        let remote = history_commit(path, tree, 1001, &[&right]);
        let disconnected = history_commit(path, tree, 1002, &[]);
        git(path, &["update-ref", "refs/heads/main", &merge]);
        git(path, &["update-ref", "refs/remotes/origin/topic", &remote]);
        git(
            path,
            &["update-ref", "refs/tags/disconnected", &disconnected],
        );

        // The fixture has distinct dates; assert its full order without using another walker.
        let mut expected = vec![disconnected, remote, merge];
        expected.extend(left.into_iter().rev());
        expected.extend([right, root]);
        let repository = path;
        #[cfg(not(feature = "grit-read"))]
        let repository = &git2::Repository::open(repository).expect("repository");
        let mut traversal = HistoryTraversal::new(repository, 7, 11).expect("traversal");
        let mut cursor = None;
        let mut entries = Vec::new();
        loop {
            let page = traversal.page(7, cursor).expect("page");
            assert!(page.entries.len() <= HISTORY_PAGE_SIZE);
            assert!(traversal.pending.len() <= 1);
            cursor = page.next;
            entries.extend(page.entries);
            assert_eq!(traversal.offset, entries.len());
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.id.clone())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(entries.len(), HISTORY_PAGE_SIZE * 2 + 5);
        assert_eq!(
            entries
                .iter()
                .map(|entry| &entry.id)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            entries.len()
        );
        for (index, entry) in entries.iter().enumerate() {
            for parent in &entry.parents {
                assert!(
                    entries
                        .iter()
                        .position(|entry| &entry.id == parent)
                        .expect("parent row")
                        > index
                );
            }
        }
        assert!(
            entries
                .iter()
                .any(|entry| entry.decorations.contains(&"disconnected".to_owned()))
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.decorations.contains(&"origin/topic".to_owned()))
        );
        assert!(traversal.page(7, cursor).is_err());
    }

    #[test]
    fn history_exhaustion_covers_empty_and_exact_page_boundaries() {
        let temp = tempfile::tempdir().expect("repository directory");
        let repository = temp.path();
        init_repo(repository);
        #[cfg(not(feature = "grit-read"))]
        let repository = &git2::Repository::open(repository).expect("repository");
        let mut empty = HistoryTraversal::new(repository, 1, 1).expect("empty traversal");
        let page = empty.page(1, None).expect("empty page");
        assert_eq!(page.entries.len(), 0);
        assert!(page.next.is_none());

        let path = temp.path();
        let tree = git(path, &["mktree"]);
        let mut parent = None;
        for time in 0..i64::try_from(HISTORY_PAGE_SIZE).unwrap() {
            parent = Some(history_commit(
                path,
                tree.trim(),
                time,
                parent.as_deref().as_slice(),
            ));
        }
        git(path, &["update-ref", "refs/heads/main", &parent.unwrap()]);
        let mut traversal = HistoryTraversal::new(repository, 2, 2).expect("traversal");
        let page = traversal.page(2, None).expect("exact page");
        assert_eq!(page.entries.len(), HISTORY_PAGE_SIZE);
        assert!(page.next.is_none());
    }

    #[test]
    fn history_cursors_reject_wrong_generations_sessions_and_replays() {
        let temp = tempfile::tempdir().expect("repository directory");
        let path = temp.path();
        init_repo(path);
        let tree = git(path, &["mktree"]);
        let mut parent = None;
        for time in 0..=i64::try_from(HISTORY_PAGE_SIZE).unwrap() {
            parent = Some(history_commit(
                path,
                tree.trim(),
                time,
                parent.as_deref().as_slice(),
            ));
        }
        git(path, &["update-ref", "refs/heads/main", &parent.unwrap()]);
        let repository = path;
        #[cfg(not(feature = "grit-read"))]
        let repository = &git2::Repository::open(repository).expect("repository");
        let mut traversal = HistoryTraversal::new(repository, 3, 8).expect("traversal");
        let first = traversal.page(3, None).expect("first page");
        let cursor = first.next.expect("next cursor");
        assert!(traversal.page(2, Some(cursor)).is_err());
        assert!(
            traversal
                .page(
                    3,
                    Some(HistoryCursor {
                        session: 7,
                        ..cursor
                    })
                )
                .is_err()
        );
        assert!(traversal.page(3, None).is_err());
        assert_eq!(traversal.offset, HISTORY_PAGE_SIZE);
        let last = traversal.page(3, Some(cursor)).expect("last page");
        assert_eq!(last.entries.len(), 1);
        assert!(last.next.is_none());
        assert!(traversal.page(3, Some(cursor)).is_err());
        let mut refreshed = HistoryTraversal::new(repository, 4, 9).expect("refreshed traversal");
        assert!(refreshed.page(4, Some(cursor)).is_err());
        assert_eq!(
            refreshed.page(4, None).expect("new first page").entries[0].id,
            first.entries[0].id
        );
    }

    #[test]
    fn file_stage_unstage_and_revert() {
        let fixture = Fixture::new();
        fixture.write("changed\ntwo\nthree\n");

        mutate(
            &fixture.path,
            Mutation::StageFile {
                path: "file.txt".into(),
                status: StatusItemType::Modified,
            },
        )
        .expect("stage file");
        assert_eq!(fixture.staged_paths(), "file.txt\n");

        mutate(
            &fixture.path,
            Mutation::UnstageFile {
                path: "file.txt".into(),
            },
        )
        .expect("unstage file");
        assert_eq!(fixture.staged_paths(), "");

        mutate(
            &fixture.path,
            Mutation::RevertFile {
                path: "file.txt".into(),
                #[cfg(feature = "grit-read")]
                opening_generation: 0,
            },
        )
        .expect("revert file");
        assert_eq!(
            fs::read_to_string(fixture.path.join("file.txt")).expect("read reverted file"),
            "one\ntwo\nthree\n",
        );
    }

    #[test]
    fn hunk_stage_and_unstage() {
        let fixture = Fixture::new();
        fixture.write("one\ninserted\ntwo\nthree\n");
        let hash = fixture.diff(false).hunks[0].header_hash;
        let key = DiffKey {
            path: "file.txt".into(),
            staged: false,
        };

        mutate(
            &fixture.path,
            Mutation::StageHunk {
                key: key.clone(),
                hash,
                #[cfg(feature = "grit-read")]
                snapshot: fixture.status_diff(false).stage_snapshot,
            },
        )
        .expect("stage hunk");
        let staged = fixture.diff(true);
        assert_eq!(staged.hunks.len(), 1);

        mutate(
            &fixture.path,
            Mutation::UnstageHunk {
                key: DiffKey {
                    staged: true,
                    ..key
                },
                hash: staged.hunks[0].header_hash,
                #[cfg(feature = "grit-read")]
                snapshot: status_diff_snapshot(&staged),
            },
        )
        .expect("unstage hunk");
        assert_eq!(fixture.staged_paths(), "");
    }

    #[test]
    fn line_stage_unstage_and_revert() {
        let fixture = Fixture::new();
        fixture.write("one\ninserted\ntwo\nthree\n");
        let key = DiffKey {
            path: "file.txt".into(),
            staged: false,
        };

        mutate(
            &fixture.path,
            Mutation::StageLine {
                key: key.clone(),
                line: changed_line(&fixture.diff(false)),
                #[cfg(feature = "grit-read")]
                snapshot: fixture.status_diff(false).stage_snapshot,
            },
        )
        .expect("stage line");
        let staged = fixture.diff(true);
        mutate(
            &fixture.path,
            Mutation::UnstageLine {
                key: DiffKey {
                    staged: true,
                    ..key.clone()
                },
                line: changed_line(&staged),
                #[cfg(feature = "grit-read")]
                snapshot: status_diff_snapshot(&staged),
            },
        )
        .expect("unstage line");
        assert_eq!(fixture.staged_paths(), "");

        let worktree = fixture.status_diff(false);
        mutate(
            &fixture.path,
            Mutation::RevertLine {
                key,
                line: changed_line(&worktree.diff),
                #[cfg(feature = "grit-read")]
                approval: DiscardApproval {
                    generation: 0,
                    snapshot: worktree.discard_snapshot.expect("discard snapshot"),
                },
            },
        )
        .expect("revert line");
        assert_eq!(
            fs::read_to_string(fixture.path.join("file.txt")).expect("read reverted line"),
            "one\ntwo\nthree\n",
        );
    }

    #[test]
    fn creating_remote_tracking_branch_sets_upstream_and_checks_out() {
        let fixture = Fixture::new();
        let head = fixture.head();
        git(
            &fixture.path,
            &["remote", "add", "origin", "/unused-remote"],
        );
        git(
            &fixture.path,
            &["update-ref", "refs/remotes/origin/topic", &head],
        );

        mutate(
            &fixture.path,
            Mutation::CreateBranch {
                name: "topic".into(),
                target: head,
                checkout: true,
                upstream: Some("refs/remotes/origin/topic".into()),
            },
        )
        .expect("create tracking branch");

        assert_eq!(
            git(&fixture.path, &["symbolic-ref", "HEAD"]).trim(),
            "refs/heads/topic"
        );
        assert_eq!(
            git(
                &fixture.path,
                &["rev-parse", "--symbolic-full-name", "topic@{upstream}"]
            )
            .trim(),
            "refs/remotes/origin/topic"
        );
        assert_eq!(
            git(
                &fixture.path,
                &["config", "--local", "--get", "branch.topic.remote"]
            )
            .trim(),
            "origin"
        );
        assert_eq!(
            git(
                &fixture.path,
                &["config", "--local", "--get", "branch.topic.merge"]
            )
            .trim(),
            "refs/heads/topic"
        );
    }

    #[test]
    fn creating_plain_branch_does_not_set_upstream() {
        let fixture = Fixture::new();
        let head = fixture.head();
        mutate(
            &fixture.path,
            Mutation::CreateBranch {
                name: "plain".into(),
                target: head.clone(),
                checkout: false,
                upstream: None,
            },
        )
        .expect("create plain branch");
        assert_eq!(
            git(
                &fixture.path,
                &["rev-parse", "--verify", "refs/heads/plain"]
            )
            .trim(),
            head
        );
        assert_ne!(
            git(&fixture.path, &["symbolic-ref", "HEAD"]).trim(),
            "refs/heads/plain"
        );
        assert_eq!(
            git(
                &fixture.path,
                &["for-each-ref", "--format=%(upstream)", "refs/heads/plain"]
            )
            .trim(),
            ""
        );
    }

    #[test]
    fn missing_tracking_branch_does_not_create_local_branch() {
        let fixture = Fixture::new();
        let head = fixture.head();
        assert!(
            mutate(
                &fixture.path,
                Mutation::CreateBranch {
                    name: "missing".into(),
                    target: head,
                    checkout: false,
                    upstream: Some("refs/remotes/origin/missing".into()),
                },
            )
            .is_err()
        );
        let missing = git_command(&fixture.path)
            .args(["show-ref", "--verify", "--quiet", "refs/heads/missing"])
            .output()
            .expect("check for missing branch");
        assert_eq!(missing.status.code(), Some(1), "{missing:?}");
    }

    #[cfg(not(feature = "grit-read"))]
    #[test]
    fn abort_revert_rejects_clean_state_without_discarding_edits() {
        let fixture = Fixture::new();
        fixture.write("preserve this edit\n");
        assert!(abort_revert(&legacy_repo_path(&fixture.path)).is_err());
        assert_eq!(
            fs::read_to_string(fixture.path.join("file.txt")).unwrap(),
            "preserve this edit\n"
        );
    }

    #[test]
    fn fetch_and_push_use_configured_remote() {
        let fixture = Fixture::new();
        let remote_dir = tempfile::tempdir().expect("remote directory");
        let remote = remote_dir.path();
        git(
            remote,
            &[
                "init",
                "--bare",
                "--initial-branch=main",
                "--object-format=sha1",
                "--template=",
            ],
        );
        git(
            &fixture.path,
            &[
                "remote",
                "add",
                "origin",
                remote.to_str().expect("UTF-8 remote path"),
            ],
        );
        let (events, _receiver) = crossbeam_channel::unbounded();

        let branch = git(&fixture.path, &["symbolic-ref", "--short", "HEAD"]);
        let branch = branch.trim();
        #[cfg(not(feature = "grit-read"))]
        push(&legacy_repo_path(&fixture.path), &events).expect("push current branch");
        #[cfg(feature = "grit-read")]
        {
            use super::remote::push::{Publication, PushWorker};

            let mut worker = PushWorker::default();
            let preview = worker
                .prepare(&fixture.path, false)
                .unwrap_or_else(|reason| {
                    panic!("{}", reason.message());
                });
            let result = worker.apply(&fixture.path, preview.token, false, &events);
            assert!(
                matches!(result, PushResult::Confirmed(Publication::Updated)),
                "{}",
                result.message()
            );
        }
        let head = fixture.head();
        assert_eq!(
            git(
                remote,
                &["rev-parse", "--verify", &format!("refs/heads/{branch}")]
            )
            .trim(),
            head
        );

        // Push may already have populated the tracking ref. Make fetch prove it can recreate it.
        let tracking = format!("refs/remotes/origin/{branch}");
        git(&fixture.path, &["update-ref", "-d", &tracking]);
        let worker = RepositoryWorker::start(fixture.path.clone());
        worker
            .commands
            .send(Command::Operate(OperationKind::Fetch))
            .expect("request fetch");
        loop {
            let completion = worker
                .completions
                .recv_timeout(Duration::from_secs(10))
                .expect("fetch completion");
            if let Completion::OperationFinished {
                kind: OperationKind::Fetch,
                result,
            } = completion
            {
                result.expect("fetch configured remote");
                break;
            }
        }
        assert_eq!(
            git(&fixture.path, &["rev-parse", "--verify", &tracking]).trim(),
            head
        );
    }

    #[test]
    fn commit_runs_hooks_in_order_and_accepts_message_mutation() {
        let fixture = Fixture::new();
        fixture.write("changed\ntwo\nthree\n");
        git(&fixture.path, &["add", "--", "file.txt"]);
        let marker = fixture.path.join(".git/hook-order");
        let marker_arg = marker
            .to_str()
            .expect("UTF-8 marker path")
            .replace('\'', "'\\''");
        install_hook(
            &fixture.path,
            "pre-commit",
            &format!("printf 'pre-output\\n'\nprintf 'pre\\n' >> '{marker_arg}'"),
        );
        install_hook(
            &fixture.path,
            "commit-msg",
            &format!(
                "printf 'commit-msg\\n' >> '{marker_arg}'\nprintf '\\nfrom-hook\\n' >> \"$1\""
            ),
        );
        install_hook(
            &fixture.path,
            "post-commit",
            &format!("printf 'post\\n' >> '{marker_arg}'"),
        );

        let (events_tx, events_rx) = crossbeam_channel::bounded(32);
        commit(
            &fixture.path,
            CommitKind::Normal,
            "subject",
            Some(&events_tx),
        )
        .expect("commit with hooks");

        let output = events_rx
            .try_iter()
            .filter_map(|event| match event {
                Completion::OperationOutput(bytes) => Some(bytes),
                _ => None,
            })
            .flatten()
            .collect::<Vec<_>>();
        let output = String::from_utf8(output).expect("UTF-8 hook events");
        assert!(output.contains("hook pre-commit started"));
        assert!(output.contains("pre-output"));
        assert!(output.contains("hook post-commit finished (0)"));

        assert!(git(&fixture.path, &["log", "-1", "--format=%B", "HEAD"]).contains("from-hook"));
        assert_eq!(
            fs::read_to_string(marker).expect("hook order"),
            "pre\ncommit-msg\npost\n"
        );
    }

    #[test]
    fn rejected_pre_commit_does_not_advance_head() {
        let fixture = Fixture::new();
        fixture.write("changed\ntwo\nthree\n");
        git(&fixture.path, &["add", "--", "file.txt"]);
        install_hook(
            &fixture.path,
            "pre-commit",
            "printf 'blocked\\n' >&2\nexit 1",
        );
        let before = fixture.head();

        let error = commit(&fixture.path, CommitKind::Normal, "subject", None)
            .expect_err("hook rejects commit");

        assert!(error.to_string().contains("blocked"));
        assert_eq!(fixture.head(), before);
    }
}
