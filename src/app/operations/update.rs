use crate::app::{
    App, View,
    diff::HunkDirection,
    keymap::{self, CommitEditorKey, ConfirmKey, TextEdit},
    operations::{CommitEditor, ConfirmAction, Confirmation, OperationState},
    status::Focus,
};
use crate::report::error_summary;
use crate::repository::{
    Command, CommitKind, Mutation, OperationKind, RemoteOperation, RepositoryError,
    RepositoryResult, RevertEvent, RevertStatus, RewordPreview,
};
use crossterm::event::KeyEvent;
use rootcause::Report;

impl App {
    pub(in crate::app) fn handle_editor_key(&mut self, key: KeyEvent) -> bool {
        let committing =
            self.operations.current.as_ref().is_some_and(|operation| {
                operation.active && operation.kind == OperationKind::Commit
            });
        let action = keymap::commit_editor(key, committing);
        if let Some(CommitEditorKey::Hide | CommitEditorKey::HideAndForward) = action {
            self.operations.commit_editor_hidden = true;
            if matches!(action, Some(CommitEditorKey::HideAndForward)) {
                self.handle_key(key);
            }
            return true;
        }
        // The editor is read-only while an operation runs, including its own commit or amend.
        if self.operations.running() {
            return true;
        }
        match action {
            Some(CommitEditorKey::Close) => {
                self.operations.commit_editor = None;
                true
            }
            Some(CommitEditorKey::Amend) => self.prepare_commit(true),
            Some(CommitEditorKey::Commit) => {
                let Some(editor) = &self.operations.commit_editor else {
                    return false;
                };
                if editor.message.trim().is_empty() {
                    self.chrome.message = Some("commit message is empty".into());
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
                let Some(editor) = &mut self.operations.commit_editor else {
                    return false;
                };
                match edit {
                    TextEdit::Insert(character) => editor.message.push(character),
                    TextEdit::Newline => editor.message.push('\n'),
                    TextEdit::Backspace => {
                        editor.message.pop();
                    }
                    _ => return false,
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
                if self
                    .operations
                    .confirmation
                    .as_ref()
                    .is_some_and(|confirmation| confirmation.action.is_revert())
                    && self.revert_controls_blocked()
                {
                    self.chrome.message = Some(
                        "Wait for the current operation before changing the repository".into(),
                    );
                    return true;
                }
                let Some(confirmation) = self.operations.confirmation.take() else {
                    return false;
                };
                match confirmation.action {
                    ConfirmAction::ApprovePush => {
                        if self.revert_controls_blocked() {
                            self.chrome.message =
                                Some("Wait for the current operation before pushing".into());
                            self.operations.confirmation = Some(confirmation);
                        } else {
                            self.queue_operation(RemoteOperation::Push);
                        }
                    }
                    ConfirmAction::Mutation(mutation) => self.send_mutation(mutation),
                    ConfirmAction::ApproveRevert(id) => {
                        self.request_revert(crate::repository::RevertCommand::Approve(id));
                    }
                    ConfirmAction::Reword { preview } => {
                        if self
                            .queue_repository(Command::ApplyReword { preview })
                            .is_ok()
                        {
                            self.operations.queued_writes += 1;
                            self.chrome.message = None;
                        }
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
                true
            }
            ConfirmKey::Decline | ConfirmKey::Dismiss => {
                let Some(confirmation) = self.operations.confirmation.take() else {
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
                    _ => (),
                }
                true
            }
        }
    }

    fn revert_controls_blocked(&self) -> bool {
        // A refresh is read-only and queued on the same worker, so it does not block.
        self.operations.changing()
    }

    pub(in crate::app) fn request_revert(
        &mut self,
        command: crate::repository::RevertCommand,
    ) -> bool {
        if self.operations.revert == crate::repository::RevertStatus::Unmanaged {
            self.chrome.message = Some(crate::repository::UNMANAGED_REVERT.into());
            return true;
        }
        if self.revert_controls_blocked() {
            return false;
        }
        if matches!(
            command,
            crate::repository::RevertCommand::PreviewPrepare { .. }
        ) && self.operations.commit_editor.is_some()
        {
            self.chrome.message =
                Some("Close the existing commit editor before preparing a revert".into());
            return true;
        }
        let runs_operation = matches!(
            command,
            crate::repository::RevertCommand::Approve(_)
                | crate::repository::RevertCommand::Continue { .. }
        );
        self.operations.revert_request = self.queue_repository(Command::Revert(command)).is_ok();
        if self.operations.revert_request && runs_operation {
            self.start_operation_state(OperationKind::Commit);
        }
        if self.operations.revert_request {
            self.chrome.message = None;
        }
        self.operations.revert_request
    }

    pub(in crate::app) fn prepare_commit(&mut self, amend: bool) -> bool {
        match self.operations.revert {
            crate::repository::RevertStatus::Owned(operation) => {
                if amend {
                    self.chrome.message = Some("Finish or abort the revert before amending".into());
                    return true;
                }
                return self
                    .request_revert(crate::repository::RevertCommand::Continue { operation });
            }
            crate::repository::RevertStatus::Unmanaged => {
                self.chrome.message = Some(crate::repository::UNMANAGED_REVERT.into());
                return true;
            }
            crate::repository::RevertStatus::None => (),
        }
        // Queued edits can still change what is staged.
        if self.operations.changing() || self.status.staged_tree.file_count() == 0 && !amend {
            return false;
        }
        if self
            .queue_repository(Command::PrepareCommit { amend })
            .is_err()
        {
            return false;
        }
        self.start_operation_state(OperationKind::Commit);
        self.operations.preparing_commit = true;
        true
    }

    pub(in crate::app) fn send_mutation(&mut self, mutation: Mutation) {
        // A discard confirmed against an older Status snapshot could hit a different change.
        if let Mutation::Edit(edit) = &mutation
            && edit
                .action
                .opening_generation()
                .is_some_and(|opening| opening != self.refresh.generation)
        {
            self.chrome.message = Some("Status changed; refresh and select the file again".into());
            return;
        }
        if self.wait_for_operation() {
            return;
        }
        if self
            .queue_repository(Command::Mutate {
                generation: self.refresh.generation,
                mutation,
            })
            .is_ok()
        {
            self.operations.queued_writes += 1;
            self.chrome.message = None;
        }
    }

    /// Sends a `Command::Commit`; the commit shows in the operation drawer like Fetch and Push.
    fn send_commit(&mut self, command: Command) {
        if self.wait_for_operation() || self.queue_repository(command).is_err() {
            return;
        }
        self.chrome.message = None;
        // A commit keeps the output of the operation before it; hooks append to it.
        if let Some(operation) = &mut self.operations.current {
            operation.kind = OperationKind::Commit;
            operation.started = self.context.now;
            operation.active = true;
        } else {
            self.start_operation_state(OperationKind::Commit);
        }
    }

    fn wait_for_operation(&mut self) -> bool {
        if self.operations.running() {
            self.chrome.message =
                Some("Wait for the current operation before changing the repository".into());
        }
        self.operations.running()
    }

    pub(in crate::app) fn start_operation(&mut self, operation: RemoteOperation) -> bool {
        if self.revert_controls_blocked() {
            let action = match operation {
                RemoteOperation::Fetch => "fetching",
                RemoteOperation::Push => "pushing",
            };
            self.chrome.message = Some(format!("Wait for the current operation before {action}"));
            return true;
        }
        if matches!(operation, RemoteOperation::Push) {
            self.operations.confirmation = Some(crate::app::operations::Confirmation {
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
        self.chrome.message = None;
        self.start_operation_state(operation.into());
        true
    }

    fn start_operation_state(&mut self, kind: OperationKind) {
        self.operations.current = Some(OperationState {
            kind,
            started: self.context.now,
            output: Vec::new(),
            drawer_open: false,
            scroll: 0,
            active: true,
            ansi_escape: false,
        });
    }

    pub(in crate::app) fn append_operation_output(&mut self, bytes: &[u8]) {
        let Some(operation) = &mut self.operations.current else {
            return;
        };
        if operation.kind != OperationKind::Commit {
            operation.drawer_open = true;
        }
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
        if operation.output.len() > OPERATION_OUTPUT_LIMIT {
            let excess = operation.output.len() - OPERATION_OUTPUT_LIMIT;
            operation.output.drain(..excess);
        }
        operation.scroll = u16::try_from(
            operation
                .output
                .split(|&byte| byte == b'\n')
                .count()
                .saturating_sub(2),
        )
        .unwrap_or(u16::MAX);
    }

    pub(in crate::app) fn scroll_output(&mut self, direction: HunkDirection) -> bool {
        self.operations.current.as_mut().is_some_and(|operation| {
            operation.scroll = match direction {
                HunkDirection::Previous => operation.scroll.saturating_sub(1),
                HunkDirection::Next => operation.scroll.saturating_add(1),
            };
            true
        })
    }

    /// Opens the commit editor `prepare_commit` asked for.
    pub(in crate::app) fn complete_prepared_commit(&mut self, kind: CommitKind, message: String) {
        self.finish_commit_preparation();
        self.chrome.message = None;
        self.operations.commit_editor_hidden = false;
        self.operations.commit_editor = Some(CommitEditor { kind, message });
    }

    pub(in crate::app) fn fail_commit_preparation(&mut self, error: &Report<RepositoryError>) {
        let message = error_summary(error);
        self.operations.commit_editor_hidden = false;
        self.finish_commit_preparation();
        self.append_operation_output(format!("{message}\n").as_bytes());
        self.chrome.message = Some(message);
    }

    fn finish_commit_preparation(&mut self) {
        self.operations.preparing_commit = false;
        if let Some(operation) = &mut self.operations.current
            && operation.kind == OperationKind::Commit
        {
            operation.active = false;
        }
    }

    /// Asks to approve the history rewrite the reword preview describes.
    pub(in crate::app) fn complete_reword_preview(
        &mut self,
        result: RepositoryResult<RewordPreview>,
    ) {
        match result {
            Ok(preview) => {
                self.operations.confirmation = Some(Confirmation {
                    title: "Rewrite history",
                    prompt: preview.prompt,
                    action: ConfirmAction::Reword {
                        preview: preview.id,
                    },
                });
            }
            Err(error) => self.chrome.message = Some(error_summary(&error)),
        }
    }

    pub(in crate::app) fn complete_mutation(
        &mut self,
        result: RepositoryResult<()>,
        reworded: Option<String>,
    ) {
        // The worker answers every accepted `Mutate` and `ApplyReword` in order.
        self.operations.queued_writes = self.operations.queued_writes.saturating_sub(1);
        if result.is_ok()
            && let Some(id) = reworded
        {
            self.review.mark_commit_stale(&id);
            self.history.restore = None;
            self.history.reword_index = Some(self.history.selected);
        }
        self.chrome.message = result.err().as_ref().map(error_summary);
        self.reload();
        if self.view == View::History {
            self.request_history();
            self.request_branches();
        }
    }

    /// Ends a commit, fetch or push in the operation drawer and reloads what it changed.
    pub(in crate::app) fn complete_operation(
        &mut self,
        kind: OperationKind,
        result: RepositoryResult<()>,
    ) {
        if kind == OperationKind::Commit {
            self.operations.commit_editor_hidden = false;
        }
        let refresh_history = kind == OperationKind::Commit && result.is_ok();
        if let Some(operation) = &mut self.operations.current
            && operation.kind == kind
        {
            operation.active = false;
            if let Err(error) = &result {
                if kind != OperationKind::Commit {
                    operation.drawer_open = true;
                }
                self.chrome.message = Some(error_summary(error));
            }
            if kind == OperationKind::Commit && result.is_ok() {
                self.operations.commit_editor = None;
            }
        }
        let summary = match result {
            Ok(()) => format!("{} finished\n", kind.label()),
            Err(error) => format!("{} failed: {}\n", kind.label(), error_summary(&error)),
        };
        self.append_operation_output(summary.as_bytes());
        self.reload();
        if refresh_history {
            self.request_history();
        }
    }

    pub(in crate::app) fn complete_revert(&mut self, event: RevertEvent) {
        self.operations.revert_request = false;
        self.finish_commit_preparation();
        let message = match event {
            RevertEvent::Preview(Ok(preview)) => {
                self.operations.confirmation = Some(Confirmation {
                    title: preview.title,
                    prompt: preview.prompt,
                    action: ConfirmAction::ApproveRevert(preview.id),
                });
                return;
            }
            RevertEvent::Finished(Ok(status)) => {
                self.operations.revert = status;
                if matches!(status, RevertStatus::Owned(_)) {
                    self.view = View::Status;
                    self.status.focus = Focus::Unstaged;
                    self.diff.fullscreen = false;
                    "Revert has conflicts. Resolve and stage each file · c continue · A abort"
                        .into()
                } else {
                    self.request_history();
                    "Revert committed".into()
                }
            }
            RevertEvent::Aborted(Ok(())) => {
                self.operations.revert = RevertStatus::None;
                "Revert aborted".into()
            }
            RevertEvent::Preview(Err(error))
            | RevertEvent::Finished(Err(error))
            | RevertEvent::Aborted(Err(error)) => error_summary(&error),
        };
        self.append_operation_output(format!("{message}\n").as_bytes());
        self.reload();
        self.chrome.message = Some(message);
    }
}

pub(in crate::app) const OPERATION_OUTPUT_LIMIT: usize = 1024 * 1024;
