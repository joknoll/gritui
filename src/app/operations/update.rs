use crate::app::{
    App,
    keymap::{self, CommitEditorKey, ConfirmKey, TextEdit},
    operations::{ConfirmAction, OperationState},
};
use crate::repository::{Command, Mutation, OperationKind};
use crossterm::event::KeyEvent;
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
        if self.operations.busy || self.operations.current.as_ref().is_some_and(|op| op.active) {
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
                    self.send_mutation(Mutation::Commit {
                        kind: editor.kind,
                        message: editor.message.clone(),
                    });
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
                            self.queue_operation(
                                OperationKind::Push,
                                Command::Operate(OperationKind::Push),
                            );
                        }
                    }
                    ConfirmAction::Mutation(mutation) => self.send_mutation(mutation),
                    ConfirmAction::ApproveRevert(id) => {
                        self.request_revert(crate::repository::RevertCommand::Approve(id));
                    }
                    ConfirmAction::Reword { preview } => {
                        self.operations.busy = self
                            .queue_repository(Command::ApplyReword { preview })
                            .is_ok();
                        self.chrome.message = (!self.operations.busy)
                            .then(|| "repository operation queue is full".into());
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
        let busy = self.operations.busy;
        // Refresh is read-only and queued on the same worker. Do not lose a key press to it.
        let busy = self.operations.revert_request || (busy && !self.refresh.status_in_flight);
        busy || self.operations.current.as_ref().is_some_and(|op| op.active)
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
            self.operations.current = Some(OperationState {
                kind: OperationKind::Commit,
                started: self.context.now,
                output: Vec::new(),
                drawer_open: false,
                scroll: 0,
                active: true,
                ansi_escape: false,
            });
        }
        self.operations.busy = self.operations.revert_request || self.refresh.status_in_flight;
        self.chrome.message =
            (!self.operations.revert_request).then(|| "repository operation queue is full".into());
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
        if self.operations.busy
            || self
                .operations
                .current
                .as_ref()
                .is_some_and(|operation| operation.active)
            || self.status.staged_tree.file_count() == 0 && !amend
        {
            return false;
        }
        self.operations.busy = true;
        self.operations.current = Some(OperationState {
            kind: OperationKind::Commit,
            started: self.context.now,
            output: Vec::new(),
            drawer_open: false,
            scroll: 0,
            active: true,
            ansi_escape: false,
        });
        if self
            .queue_repository(Command::PrepareCommit { amend })
            .is_err()
        {
            self.operations.busy = false;
            self.operations.current = None;
            self.chrome.message = Some("repository operation queue is full".into());
            return false;
        }
        true
    }

    pub(in crate::app) fn send_mutation(&mut self, mutation: Mutation) {
        if match &mutation {
            Mutation::RevertFile {
                opening_generation, ..
            } => *opening_generation != self.refresh.generation,
            Mutation::RevertHunk { approval, .. } | Mutation::RevertLine { approval, .. } => {
                approval.generation != self.refresh.generation
            }
            _ => false,
        } {
            self.chrome.message = Some("Status changed; refresh and select the file again".into());
            return;
        }
        if self
            .operations
            .current
            .as_ref()
            .is_some_and(|operation| operation.active)
        {
            self.chrome.message =
                Some("Wait for the current operation before changing the repository".into());
            return;
        }
        self.operations.busy = true;
        self.chrome.message = None;
        if matches!(&mutation, Mutation::Commit { .. }) {
            if let Some(operation) = &mut self.operations.current {
                operation.kind = OperationKind::Commit;
                operation.started = self.context.now;
                operation.active = true;
            } else {
                self.operations.current = Some(OperationState {
                    kind: OperationKind::Commit,
                    started: self.context.now,
                    output: Vec::new(),
                    drawer_open: false,
                    scroll: 0,
                    active: true,
                    ansi_escape: false,
                });
            }
        }
        if self
            .queue_repository(Command::Mutate {
                generation: self.refresh.generation,
                mutation,
            })
            .is_err()
        {
            self.operations.busy = false;
            if let Some(operation) = &mut self.operations.current
                && operation.kind == OperationKind::Commit
            {
                operation.active = false;
            }
            self.chrome.message = Some("repository operation queue is full".into());
        }
    }

    pub(in crate::app) fn start_operation(&mut self, kind: OperationKind) -> bool {
        if self.operations.busy
            || self
                .operations
                .current
                .as_ref()
                .is_some_and(|operation| operation.active)
        {
            return false;
        }
        if kind == OperationKind::Push {
            self.operations.confirmation = Some(crate::app::operations::Confirmation {
                title: "Confirm push",
                prompt: "Push using this repository's configured remote and refspecs?".into(),
                action: ConfirmAction::ApprovePush,
            });
            return true;
        }
        self.queue_operation(kind, Command::Operate(kind))
    }

    fn queue_operation(&mut self, kind: OperationKind, command: Command) -> bool {
        if self.queue_repository(command).is_err() {
            self.chrome.message = Some("repository operation queue is full".into());
            return false;
        }
        self.operations.busy = true;
        self.chrome.message = None;
        self.operations.current = Some(OperationState {
            kind,
            started: self.context.now,
            output: Vec::new(),
            drawer_open: false,
            scroll: 0,
            active: true,
            ansi_escape: false,
        });
        true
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
}

pub(in crate::app) const OPERATION_OUTPUT_LIMIT: usize = 1024 * 1024;
