use std::{
    fs, io,
    path::{Path, PathBuf},
};

use grit_lib::{
    error::Error as GritError,
    objects::ObjectId,
    porcelain::revert::{PrepareRevertOutcome, PreparedRevert, RevertAbort},
    progress::{CancelToken, NullProgress},
    repo::Repository,
    state::HeadState,
    worktree::WorktreeError,
};
use rootcause::{Report, prelude::ResultExt};

use super::{RepositoryError, RepositoryResult, commit, discovery::discover};
use crate::repository::CommitKind;

pub enum RevertCommand {
    PreviewPrepare {
        source: String,
    },
    PreviewAbort {
        operation: u64,
    },
    Approve(u64),
    Continue {
        operation: u64,
        draft: Option<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RevertStatus {
    None,
    Owned(u64),
    Unmanaged,
}

pub const UNMANAGED_REVERT: &str =
    "Can't manage this revert in GritUI. Finish it outside this session.";

pub enum RevertEvent {
    Preview(RepositoryResult<RevertPreview>),
    Prepared(RepositoryResult<OpenedRevert>),
    Editor(RepositoryResult<RevertEditor>),
    Aborted(RepositoryResult<Option<String>>),
    Warning(String),
}

pub struct RevertPreview {
    pub id: u64,
    pub title: &'static str,
    pub prompt: String,
}

pub struct OpenedRevert {
    pub operation: u64,
    // Checkout may succeed even if opening the editor fails. Keep ownership in that case.
    pub editor: Option<RepositoryResult<RevertEditor>>,
}

pub struct RevertEditor {
    pub kind: CommitKind,
    pub message: String,
    pub warning: Option<String>,
}

#[derive(Default)]
pub(in crate::repository) struct RevertWorker {
    serial: u64,
    approval: Option<(u64, Approval)>,
    active: Option<Active>,
}

struct Active {
    id: u64,
    operation: PreparedRevert,
    editor: Option<(u64, ObjectId)>,
}

enum Approval {
    Prepare {
        git_dir: PathBuf,
        worktree: PathBuf,
        head: HeadState,
        source: ObjectId,
    },
    Abort {
        operation: u64,
        approved: RevertAbort,
    },
}

impl RevertWorker {
    pub(in crate::repository) fn active(&self) -> bool {
        self.active.is_some()
    }

    pub(in crate::repository) fn status(
        &mut self,
        repo: &Repository,
        in_progress: bool,
    ) -> RevertStatus {
        if let Some(active) = &self.active
            && active.operation.validate(repo).is_ok()
        {
            return RevertStatus::Owned(active.id);
        }
        if has_revert_marker(repo) {
            return RevertStatus::Unmanaged;
        }
        self.active = None;
        if in_progress {
            RevertStatus::Unmanaged
        } else {
            RevertStatus::None
        }
    }

    pub(in crate::repository) fn handle(
        &mut self,
        root: &Path,
        command: RevertCommand,
        output: &mut dyn FnMut(Vec<u8>),
    ) -> RevertEvent {
        match command {
            RevertCommand::PreviewPrepare { source } => {
                self.approval = None;
                let result = self.preview_prepare(root, &source);
                RevertEvent::Preview(result)
            }
            RevertCommand::PreviewAbort { operation } => {
                self.approval = None;
                let result = self.preview_abort(root, operation);
                RevertEvent::Preview(result)
            }
            RevertCommand::Continue { operation, draft } => {
                self.approval = None;
                RevertEvent::Editor(self.open_editor(root, operation, draft, output))
            }
            RevertCommand::Approve(id) => {
                let Some((_, approval)) = self.approval.take_if(|(approved, _)| *approved == id)
                else {
                    return RevertEvent::Preview(Err(error(
                        "revert approval expired; preview it again",
                    )));
                };
                match approval {
                    Approval::Prepare {
                        git_dir,
                        worktree,
                        head,
                        source,
                    } => RevertEvent::Prepared(
                        self.prepare(root, &git_dir, &worktree, &head, source, output),
                    ),
                    Approval::Abort {
                        operation,
                        approved,
                    } => RevertEvent::Aborted(self.abort(root, operation, approved, output)),
                }
            }
        }
    }

    fn preview_prepare(&mut self, root: &Path, source: &str) -> RepositoryResult<RevertPreview> {
        let repo =
            discover(root).context(RepositoryError::Operation("opening revert repository"))?;
        match self.status(&repo, false) {
            RevertStatus::Owned(_) => return Err(error("finish or abort the active revert first")),
            RevertStatus::Unmanaged => return Err(error(UNMANAGED_REVERT)),
            RevertStatus::None => (),
        }
        let worktree = repo
            .work_tree()
            .ok_or_else(|| error("revert requires a worktree"))?;
        let oid = ObjectId::from_hex(source)
            .context(RepositoryError::Operation("reading revert target"))?;
        if oid.to_hex() != source {
            return Err(error("revert requires a full commit ID"));
        }
        let commit = repo
            .objects()
            .read_commit(&oid)
            .context(RepositoryError::Operation("reading revert target"))?;
        if commit.parents.len() > 1 {
            return Err(error("reverting merge commits requires mainline selection"));
        }
        let head = repo
            .references()
            .head()
            .context(RepositoryError::Operation("reading revert HEAD"))?;
        let tip = head
            .oid()
            .ok_or_else(|| error("revert requires an existing HEAD"))?
            .to_hex();
        let branch = head.branch_name().unwrap_or("detached HEAD");
        let prompt = format!(
            "Stage the inverse of {} on {branch} ({})?\nRequires a clean index and worktree. Does not commit.\nContinue or abort here before quitting GritUI.",
            &source[..8],
            &tip[..8]
        );
        let approval = Approval::Prepare {
            git_dir: repo.git_dir().to_owned(),
            worktree: worktree.to_owned(),
            head,
            source: oid,
        };
        Ok(self.remember(approval, "Revert commit", prompt))
    }

    fn prepare(
        &mut self,
        root: &Path,
        git_dir: &Path,
        worktree: &Path,
        head: &HeadState,
        source: ObjectId,
        output: &mut dyn FnMut(Vec<u8>),
    ) -> RepositoryResult<OpenedRevert> {
        if self.active() {
            return Err(error("finish or abort the active revert first"));
        }
        let repo =
            discover(root).context(RepositoryError::Operation("opening revert repository"))?;
        guard_unmanaged_revert(&repo)?;
        if repo.git_dir() != git_dir || repo.work_tree() != Some(worktree) {
            return Err(error("worktree changed after revert approval"));
        }
        let (operation, outcome) = repo
            .merge()
            .prepare_revert(source, head, &mut NullProgress, CancelToken::never_ref())
            .map_err(|error| revert_write_error("preparing revert", error, output))?;
        let id = self.next_id();
        self.active = Some(Active {
            id,
            operation,
            editor: None,
        });
        let editor = matches!(outcome, PrepareRevertOutcome::Prepared { .. })
            .then(|| self.open_editor(root, id, None, output));
        Ok(OpenedRevert {
            operation: id,
            editor,
        })
    }

    fn open_editor(
        &mut self,
        root: &Path,
        id: u64,
        draft: Option<String>,
        output: &mut dyn FnMut(Vec<u8>),
    ) -> RepositoryResult<RevertEditor> {
        let editor = self.next_id();
        let active = self.active_mut(id)?;
        active.editor = None;
        let repo = discover(root).context(RepositoryError::Operation("opening revert editor"))?;
        let phase = RepositoryError::Operation("checking staged revert");
        let before = active.operation.staged_tree(&repo).context(phase)?;
        let mut message = draft.unwrap_or_else(|| active.operation.message().to_owned());
        let warning = commit::prepare_revert_message(&repo, &mut message, output)?;
        let after = active
            .operation
            .staged_tree(&repo)
            .context(RepositoryError::Operation("checking staged revert"))?;
        if after != before {
            return Err(error(
                "prepare-commit-msg changed the staged revert; review it and continue again",
            ));
        }
        active.editor = Some((editor, before));
        Ok(RevertEditor {
            kind: CommitKind::PreparedRevert {
                operation: id,
                editor,
            },
            message,
            warning,
        })
    }

    pub(in crate::repository) fn submit(
        &mut self,
        root: &Path,
        id: u64,
        editor: u64,
        message: &str,
        output: &mut dyn FnMut(Vec<u8>),
    ) -> RepositoryResult<Option<String>> {
        self.approval = None;
        let active = self.active_mut(id)?;
        let (_, tree) = active
            .editor
            .filter(|(approved, _)| *approved == editor)
            .ok_or_else(|| error("revert editor expired; continue the revert again"))?;
        let repo =
            discover(root).context(RepositoryError::Operation("opening revert repository"))?;
        let warning = commit::submit_revert(&repo, &active.operation, tree, message, output)?;
        self.active = None;
        Ok(warning)
    }

    fn preview_abort(&mut self, root: &Path, id: u64) -> RepositoryResult<RevertPreview> {
        let active = self.active_mut(id)?;
        let repo =
            discover(root).context(RepositoryError::Operation("opening revert repository"))?;
        let approved = active
            .operation
            .preview_abort(&repo)
            .context(RepositoryError::Operation("previewing revert abort"))?;
        let count = approved.paths().count();
        let names = approved
            .paths()
            .take(3)
            .map(super::status_path_label)
            .collect::<Vec<_>>()
            .join(", ");
        let details = if count > 3 {
            format!(" ({names}, …)")
        } else if count > 0 {
            format!(" ({names})")
        } else {
            String::new()
        };
        let prompt = format!(
            "Discard staged and working edits at {count} revert path(s)?\nThis also discards your conflict resolutions.\nChanges at other paths are kept.{details}"
        );
        Ok(self.remember(
            Approval::Abort {
                operation: id,
                approved,
            },
            "Abort revert",
            prompt,
        ))
    }

    fn abort(
        &mut self,
        root: &Path,
        id: u64,
        approved: RevertAbort,
        output: &mut dyn FnMut(Vec<u8>),
    ) -> RepositoryResult<Option<String>> {
        let active = self.active_mut(id)?;
        let repo =
            discover(root).context(RepositoryError::Operation("opening revert repository"))?;
        let warning = active
            .operation
            .abort(&repo, approved, &mut NullProgress, CancelToken::never_ref())
            .map_err(|error| revert_write_error("aborting revert", error, output))?;
        self.active = None;
        Ok(warning.map(|err| format!("Revert aborted, but marker cleanup failed: {err}")))
    }

    fn active_mut(&mut self, id: u64) -> RepositoryResult<&mut Active> {
        self.active.as_mut().filter(|active| active.id == id)
            .ok_or_else(|| error("revert operation expired; only this session's prepared revert can be continued or aborted"))
    }

    fn remember(
        &mut self,
        approval: Approval,
        title: &'static str,
        prompt: String,
    ) -> RevertPreview {
        let id = self.next_id();
        self.approval = Some((id, approval));
        RevertPreview { id, title, prompt }
    }

    fn next_id(&mut self) -> u64 {
        self.serial = self.serial.wrapping_add(1);
        self.serial
    }
}

fn revert_write_error(
    phase: &'static str,
    error: GritError,
    output: &mut dyn FnMut(Vec<u8>),
) -> Report<RepositoryError> {
    let phase = if let GritError::Worktree(WorktreeError::CheckoutRollbackIncomplete {
        unrestored,
        ..
    }) = &error
    {
        output(format!("Revert rollback incomplete: {error}\n").into_bytes());
        for path in unrestored {
            output(format!("{path}\n").into_bytes());
        }
        "Revert rollback incomplete; see commit output (O)"
    } else {
        phase
    };
    Report::<GritError>::new(error).context(RepositoryError::Operation(phase))
}

pub(super) fn guard_unmanaged_revert(repo: &Repository) -> RepositoryResult<()> {
    if has_revert_marker(repo) {
        return Err(error(UNMANAGED_REVERT));
    }
    Ok(())
}

fn has_revert_marker(repo: &Repository) -> bool {
    !matches!(fs::symlink_metadata(repo.git_dir().join("REVERT_HEAD")), Err(err) if err.kind() == io::ErrorKind::NotFound)
}

fn error(text: &'static str) -> Report<RepositoryError> {
    Report::new(RepositoryError::Operation(text))
}
