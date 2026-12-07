use crate::app::{
    View,
    chrome::{Pager, Prompt},
    input::{Foreground, Modal},
    keymap::{self, CommitEditorKey, ConfirmKey, TextEdit},
    operations::{
        CommitDraft, CommitEditor, ConfirmAction, Confirmation, OperationPhase, OperationState,
    },
    refresh::WriteRefresh,
    status::Focus,
    update::Reducer,
};
use crate::report::error_summary;
use crate::repository::{
    Command, CommitKind, Mutation, MutationOutcome, OperationKind, RemoteOperation,
    RepositoryError, RepositoryResult, RevertEvent, RevertStatus, WriteReceipt,
};
use crossterm::event::KeyEvent;
use rootcause::Report;

impl Reducer<'_> {
    pub(in crate::app) fn handle_editor_key(&mut self, key: KeyEvent) -> bool {
        let committing = self
            .app
            .operations
            .current
            .as_ref()
            .is_some_and(|operation| {
                operation.phase.running() && operation.phase.kind() == OperationKind::Commit
            });
        let action = keymap::commit_editor(key, committing);
        if let Some(CommitEditorKey::Hide | CommitEditorKey::HideAndForward) = action {
            self.app.operations.commit_draft.hide();
            if matches!(action, Some(CommitEditorKey::HideAndForward)) {
                self.handle_key(key);
            }
            return true;
        }
        // The editor is read-only while an operation runs, including its own commit or amend.
        if self.app.operations.running() {
            return true;
        }
        match action {
            Some(CommitEditorKey::Close) => {
                self.app.operations.commit_draft = CommitDraft::Empty;
                true
            }
            Some(CommitEditorKey::Amend) => self.prepare_commit(true),
            Some(CommitEditorKey::Commit) => {
                let Some(editor) = self.app.operations.commit_draft.open_editor() else {
                    return false;
                };
                if editor.message.trim().is_empty() {
                    self.app.chrome.message = Some("commit message is empty".into());
                } else {
                    let command = Command::Commit {
                        kind: editor.kind,
                        message: editor.message.clone(),
                    };
                    self.send_commit(command);
                }
                true
            }
            Some(CommitEditorKey::Edit(edit)) => {
                let Some(editor) = self.app.operations.commit_draft.open_editor_mut() else {
                    return false;
                };
                match edit {
                    TextEdit::Insert(character) => editor.message.push(character),
                    TextEdit::Newline => editor.message.push('\n'),
                    TextEdit::Backspace => {
                        editor.message.pop();
                    }
                    TextEdit::Indent
                    | TextEdit::Left
                    | TextEdit::Right
                    | TextEdit::Home
                    | TextEdit::End
                    | TextEdit::Up
                    | TextEdit::Down
                    | TextEdit::Delete => return false,
                }
                true
            }
            Some(CommitEditorKey::Hide | CommitEditorKey::HideAndForward) | None => false,
        }
    }

    pub(in crate::app) fn handle_confirmation_key(&mut self, key: KeyEvent) -> bool {
        let Some(action) = keymap::confirm(key) else {
            return false;
        };
        match action {
            ConfirmKey::Accept => {
                if matches!(self.app.modal(), Some(Modal::Confirmation(confirmation)) if confirmation.action.is_revert())
                    && self.app.operations.changing()
                {
                    self.app.chrome.message = Some(
                        "Wait for the current operation before changing the repository".into(),
                    );
                    return true;
                }
                let Some(Prompt::Repository(confirmation)) = self.app.foreground.take_prompt()
                else {
                    return false;
                };
                match confirmation.action {
                    ConfirmAction::ApprovePush => {
                        if self.app.operations.changing() {
                            self.app.chrome.message =
                                Some("Wait for the current operation before pushing".into());
                            self.app.show_confirmation(confirmation);
                        } else {
                            self.queue_operation(RemoteOperation::Push);
                        }
                    }
                    ConfirmAction::Mutation(mutation) => self.send_mutation(mutation),
                    ConfirmAction::ApproveRevert(id) => {
                        self.request_revert(crate::repository::RevertCommand::Approve(id));
                    }
                    ConfirmAction::Reword { preview } => {
                        self.request_write(|receipt| Command::ApplyReword { receipt, preview });
                    }
                    ConfirmAction::CreateBranch { name, target } => {
                        self.send_mutation(Mutation::CreateBranch {
                            name,
                            target,
                            checkout: true,
                            upstream: None,
                        });
                    }
                }
            }
            ConfirmKey::Decline | ConfirmKey::Dismiss => {
                let Some(Prompt::Repository(confirmation)) = self.app.foreground.take_prompt()
                else {
                    return matches!(action, ConfirmKey::Dismiss);
                };
                match confirmation.action {
                    ConfirmAction::CreateBranch { name, target }
                        if matches!(action, ConfirmKey::Decline) =>
                    {
                        self.send_mutation(Mutation::CreateBranch {
                            name,
                            target,
                            checkout: false,
                            upstream: None,
                        });
                    }
                    ConfirmAction::CreateBranch { .. }
                    | ConfirmAction::Mutation(_)
                    | ConfirmAction::ApproveRevert(_)
                    | ConfirmAction::ApprovePush
                    | ConfirmAction::Reword { .. } => (),
                }
            }
        }
        true
    }

    pub(in crate::app) fn request_revert(
        &mut self,
        command: crate::repository::RevertCommand,
    ) -> bool {
        if self.app.operations.revert == RevertStatus::InProgress {
            self.app.chrome.message = Some(crate::repository::REVERT_IN_PROGRESS.into());
            return true;
        }
        if self.app.operations.changing() {
            return false;
        }
        if matches!(
            command,
            crate::repository::RevertCommand::PreviewPrepare { .. }
        ) && self.app.operations.commit_draft.exists()
        {
            self.app.chrome.message =
                Some("Close the existing commit editor before preparing a revert".into());
            return true;
        }
        let approving = matches!(command, crate::repository::RevertCommand::Approve(_));
        if self.queue_repository(Command::Revert(command)).is_err() {
            return false;
        }
        if approving {
            self.start_operation_state(OperationPhase::Reverting);
        } else {
            self.app.operations.revert_preview_pending = true;
            self.app
                .chrome
                .deferred_confirmations
                .retain(|prompt| !prompt.action.is_revert());
        }
        self.app.chrome.message = None;
        true
    }

    pub(in crate::app) fn prepare_commit(&mut self, amend: bool) -> bool {
        if self.app.operations.revert == RevertStatus::InProgress {
            self.app.chrome.message = Some(crate::repository::REVERT_IN_PROGRESS.into());
            return true;
        }
        // Queued edits can still change what is staged.
        if self.app.operations.changing() || self.app.status.staged_tree.file_count() == 0 && !amend
        {
            return false;
        }
        if self
            .queue_repository(Command::PrepareCommit { amend })
            .is_err()
        {
            return false;
        }
        self.start_operation_state(OperationPhase::PreparingCommit);
        true
    }

    pub(in crate::app) fn send_mutation(&mut self, mutation: Mutation) {
        // A discard confirmed against an older Status snapshot could hit a different change.
        if let Mutation::Edit(edit) = &mutation
            && edit
                .action
                .opening_generation()
                .is_some_and(|opening| opening != self.app.refresh.generation)
        {
            self.app.chrome.message =
                Some("Status changed; refresh and select the file again".into());
            return;
        }
        if self.wait_for_operation() {
            return;
        }
        let generation = self.app.refresh.generation;
        self.request_write(|receipt| Command::Mutate {
            receipt,
            generation,
            mutation,
        });
    }

    fn request_write(&mut self, command: impl FnOnce(WriteReceipt) -> Command) {
        let Some(receipt) = self.app.operations.next_write() else {
            self.app.chrome.message = Some("repository write identifiers exhausted".into());
            return;
        };
        if self.queue_repository(command(receipt)).is_err() {
            return;
        }
        self.app.operations.admit_write(receipt);
        self.app.chrome.message = None;
    }

    /// Sends a `Command::Commit`; the commit shows in the operation drawer like Fetch and Push.
    fn send_commit(&mut self, command: Command) {
        if self.wait_for_operation() || self.queue_repository(command).is_err() {
            return;
        }
        self.app.chrome.message = None;
        // A commit keeps the output of the operation before it; hooks append to it.
        if let Some(operation) = &mut self.app.operations.current {
            operation.phase = OperationPhase::Running(OperationKind::Commit);
            operation.started = self.now;
        } else {
            self.start_operation_state(OperationPhase::Running(OperationKind::Commit));
        }
    }

    fn wait_for_operation(&mut self) -> bool {
        if self.app.operations.running() {
            self.app.chrome.message =
                Some("Wait for the current operation before changing the repository".into());
        }
        self.app.operations.running()
    }

    pub(in crate::app) fn start_operation(&mut self, operation: RemoteOperation) -> bool {
        if self.app.operations.changing() {
            let action = match operation {
                RemoteOperation::Fetch => "fetching",
                RemoteOperation::Push => "pushing",
            };
            self.app.chrome.message =
                Some(format!("Wait for the current operation before {action}"));
            return true;
        }
        if matches!(operation, RemoteOperation::Push) {
            self.app.show_confirmation(Confirmation {
                title: "Confirm push",
                prompt: "Push using this repository's configured remote and refspecs?".into(),
                action: ConfirmAction::ApprovePush,
            });
            return true;
        }
        self.queue_operation(operation)
    }

    fn queue_operation(&mut self, operation: RemoteOperation) -> bool {
        if self.queue_repository(Command::Operate(operation)).is_err() {
            return false;
        }
        self.app.chrome.message = None;
        self.start_operation_state(OperationPhase::Running(operation.into()));
        true
    }

    fn start_operation_state(&mut self, phase: OperationPhase) {
        self.app.operations.current = Some(OperationState {
            phase,
            started: self.now,
            output: Vec::new(),
            ansi_escape: false,
        });
    }

    pub(in crate::app) fn append_operation_output(&mut self, bytes: &[u8]) {
        let Some(operation) = &mut self.app.operations.current else {
            return;
        };
        for &byte in bytes {
            if operation.ansi_escape {
                if byte.is_ascii_alphabetic() {
                    operation.ansi_escape = false;
                }
                continue;
            }
            match byte {
                0x1b => operation.ansi_escape = true,
                b'\n' | b'\t' | 0x20..=0x7e | 0x80..=0xff => operation.output.push(byte),
                _ => {}
            }
        }
        if let Some(excess @ 1..) = operation.output.len().checked_sub(OPERATION_OUTPUT_LIMIT) {
            operation.output.drain(..excess);
        }
        // An open log at its end keeps following new output.
        if let Foreground::Pager(Pager::OperationLog(scroll)) = &mut self.app.foreground
            && self
                .metrics
                .operation_log
                .is_none_or(|bounds| *scroll >= bounds.maximum)
        {
            *scroll = u16::MAX;
        }
    }

    /// Opens the commit editor `prepare_commit` asked for.
    pub(in crate::app) fn complete_prepared_commit(&mut self, kind: CommitKind, message: String) {
        if !self.finish_commit_preparation() {
            return;
        }
        self.app.chrome.message = None;
        self.app.operations.commit_draft = CommitDraft::Open(CommitEditor { kind, message });
    }

    pub(in crate::app) fn fail_commit_preparation(&mut self, error: &Report<RepositoryError>) {
        let message = error_summary(error);
        if !self.finish_commit_preparation() {
            return;
        }
        self.app.operations.commit_draft.reopen();
        self.append_operation_output(format!("{message}\n").as_bytes());
        self.app.chrome.message = Some(message);
    }

    fn finish_commit_preparation(&mut self) -> bool {
        let Some(operation) = &mut self.app.operations.current else {
            return false;
        };
        if !matches!(operation.phase, OperationPhase::PreparingCommit) {
            return false;
        }
        operation.phase = OperationPhase::LogOnlyCommit;
        true
    }

    pub(in crate::app) fn prepare_reword(&mut self, id: String, message: String) {
        let revision = self.app.operations.reword_revision.wrapping_add(1);
        if self
            .queue_repository(Command::PrepareReword {
                revision,
                id,
                message,
            })
            .is_ok()
        {
            self.app.operations.reword_revision = revision;
            self.app.operations.pending_reword = Some(revision);
            self.app
                .chrome
                .deferred_confirmations
                .retain(|prompt| !matches!(prompt.action, ConfirmAction::Reword { .. }));
        }
    }

    /// Asks to approve the rewrite only if the preview answers the latest request.
    pub(in crate::app) fn complete_reword_preview(
        &mut self,
        revision: u64,
        result: RepositoryResult<String>,
    ) -> bool {
        if self
            .app
            .operations
            .pending_reword
            .take_if(|pending| *pending == revision)
            .is_none()
        {
            return false;
        }
        match result {
            Ok(prompt) => {
                self.app.offer_confirmation(Confirmation {
                    title: "Rewrite history",
                    prompt,
                    action: ConfirmAction::Reword { preview: revision },
                });
            }
            Err(error) => self.app.chrome.message = Some(error_summary(&error)),
        }
        true
    }

    pub(in crate::app) fn complete_mutation(
        &mut self,
        receipt: WriteReceipt,
        result: RepositoryResult<MutationOutcome>,
    ) -> bool {
        if !self.app.operations.finish_write(receipt) {
            return false;
        }
        if let Ok(MutationOutcome::Reworded(id)) = &result {
            self.app.review.mark_commit_stale(id);
            self.app.history.restore_row_after_reword();
        }
        self.app.chrome.message = result.err().as_ref().map(error_summary);
        // A failed mutation may have changed the repository too.
        let refresh = match self.app.view {
            View::History => WriteRefresh::HistoryAndBranches,
            View::Status | View::Files => WriteRefresh::Status,
        };
        self.reload_after_write(refresh);
        true
    }

    /// Ends a commit, fetch or push in the operation drawer and reloads what it changed.
    pub(in crate::app) fn complete_operation(
        &mut self,
        kind: OperationKind,
        result: RepositoryResult<()>,
    ) {
        let Some(operation) = &mut self.app.operations.current else {
            return;
        };
        if !matches!(operation.phase, OperationPhase::Running(current) if current == kind) {
            return;
        }
        let outcome = result.map_err(|error| error_summary(&error));
        let refresh_history = kind == OperationKind::Commit && outcome.is_ok();
        let summary = match &outcome {
            Ok(()) => format!("{} finished\n", kind.label()),
            Err(error) => {
                self.app.chrome.message = Some(error.clone());
                format!("{} failed: {error}\n", kind.label())
            }
        };
        operation.phase = OperationPhase::Finished {
            kind,
            at: self.now,
            outcome,
        };
        let mut refresh = WriteRefresh::Status;
        if refresh_history {
            self.app.operations.commit_draft = CommitDraft::Empty;
            refresh = WriteRefresh::History;
        } else if kind == OperationKind::Commit {
            self.app.operations.commit_draft.reopen();
        }
        self.append_operation_output(summary.as_bytes());
        self.reload_after_write(refresh);
    }

    pub(in crate::app) fn complete_revert(&mut self, event: RevertEvent) {
        match &event {
            RevertEvent::Preview(_)
                if std::mem::take(&mut self.app.operations.revert_preview_pending) => {}
            RevertEvent::Finished(_) => {
                let Some(operation) = &mut self.app.operations.current else {
                    return;
                };
                if !matches!(operation.phase, OperationPhase::Reverting) {
                    return;
                }
                operation.phase = OperationPhase::LogOnlyCommit;
            }
            RevertEvent::Preview(_) => return,
        }
        let (message, refresh) = match event {
            RevertEvent::Preview(Ok(preview)) => {
                self.app.offer_confirmation(Confirmation {
                    title: "Revert commit",
                    prompt: preview.prompt,
                    action: ConfirmAction::ApproveRevert(preview.id),
                });
                return;
            }
            RevertEvent::Finished(Ok(status)) => {
                self.app.operations.revert = status;
                if status == RevertStatus::InProgress {
                    self.app.view = View::Status;
                    self.app.status.focus = Focus::Unstaged;
                    self.app.diff.fullscreen = false;
                    (
                        "Revert has conflicts. Resolve them, then run git revert --continue or --abort."
                            .into(),
                        Some(WriteRefresh::Status),
                    )
                } else {
                    ("Revert committed".into(), Some(WriteRefresh::History))
                }
            }
            RevertEvent::Finished(Err(error)) => {
                (error_summary(&error), Some(WriteRefresh::Status))
            }
            RevertEvent::Preview(Err(error)) => (error_summary(&error), None),
        };
        self.append_operation_output(format!("{message}\n").as_bytes());
        if let Some(refresh) = refresh {
            self.reload_after_write(refresh);
        } else {
            self.reload();
        }
        self.app.chrome.message = Some(message);
    }
}

pub(in crate::app) const OPERATION_OUTPUT_LIMIT: usize = 1024 * 1024;
