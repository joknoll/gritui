use crate::app::{
    App, Command, CommitKind, ConfirmAction, Confirmation, KeyCode, KeyEvent, KeyModifiers,
    Mutation, OPERATION_OUTPUT_LIMIT, OperationKind, OperationState,
};
impl App {
    pub(in crate::app) fn handle_editor_key(&mut self, key: KeyEvent) -> bool {
        if self
            .operation
            .as_ref()
            .is_some_and(|operation| operation.active && operation.kind == OperationKind::Commit)
            && matches!(key.code, KeyCode::Esc | KeyCode::Char('1' | '2' | '3'))
        {
            self.commit_editor_hidden = true;
            if key.code != KeyCode::Esc {
                self.handle_key(key);
            }
            return true;
        }
        if self.busy
            || self
                .operation
                .as_ref()
                .is_some_and(|operation| operation.active)
        {
            return true;
        }
        if key.code == KeyCode::Esc {
            let abort_revert = self
                .editor
                .as_ref()
                .is_some_and(|editor| matches!(editor.kind, CommitKind::Revert));
            if abort_revert {
                self.confirmation = Some(Confirmation {
                    title: "Abort revert",
                    prompt: "Reset tracked files to HEAD and abort revert? All tracked changes and later edits will be lost.".into(),
                    action: ConfirmAction::AbortRevert,
                });
            } else {
                self.editor = None;
            }
            return true;
        }
        if key.code == KeyCode::Char('a') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return self.prepare_commit(true);
        }
        if matches!(key.code, KeyCode::Char('d' | 's'))
            && key.modifiers.contains(KeyModifiers::CONTROL)
        {
            let Some(editor) = &self.editor else {
                return false;
            };
            if editor.message.trim().is_empty() {
                self.message = Some("commit message is empty".into());
            } else {
                self.send_mutation(Mutation::Commit {
                    kind: editor.kind,
                    message: editor.message.clone(),
                });
            }
            return true;
        }
        let Some(editor) = &mut self.editor else {
            return false;
        };
        match key.code {
            KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                editor.message.push(character);
            }
            KeyCode::Enter => editor.message.push('\n'),
            KeyCode::Backspace => {
                editor.message.pop();
            }
            _ => return false,
        }
        true
    }

    pub(in crate::app) fn handle_confirmation_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('y') | KeyCode::Enter => {
                if self.confirmation.as_ref().is_some_and(|confirmation| {
                    matches!(
                        confirmation.action,
                        ConfirmAction::AbortRevert | ConfirmAction::PrepareRevert(_)
                    )
                }) && (self.busy
                    || self
                        .operation
                        .as_ref()
                        .is_some_and(|operation| operation.active))
                {
                    self.message = Some(
                        "Wait for the current operation before changing the repository".into(),
                    );
                    return true;
                }
                let Some(confirmation) = self.confirmation.take() else {
                    return false;
                };
                match confirmation.action {
                    ConfirmAction::Mutation(mutation) => self.send_mutation(mutation),
                    ConfirmAction::AbortRevert => {
                        self.send_mutation(Mutation::AbortRevert);
                        if self.busy {
                            self.editor = None;
                        }
                    }
                    ConfirmAction::PrepareRevert(id) => {
                        self.busy = true;
                        if self
                            .queue_repository(Command::PrepareRevert { id })
                            .is_err()
                        {
                            self.busy = false;
                            self.message = Some("repository operation queue is full".into());
                        }
                    }
                    ConfirmAction::Reword { preview } => {
                        self.busy = self
                            .queue_repository(Command::ApplyReword { preview })
                            .is_ok();
                        self.message =
                            (!self.busy).then(|| "repository operation queue is full".into());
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
            KeyCode::Char('n') => {
                let Some(confirmation) = self.confirmation.take() else {
                    return false;
                };
                if let ConfirmAction::CreateBranch { name, target } = confirmation.action {
                    self.send_mutation(Mutation::CreateBranch {
                        name,
                        target,
                        checkout: false,
                        upstream: None,
                    });
                }
                true
            }
            KeyCode::Esc => {
                self.confirmation = None;
                true
            }
            _ => false,
        }
    }

    pub(in crate::app) fn prepare_commit(&mut self, amend: bool) -> bool {
        if self.busy
            || self
                .operation
                .as_ref()
                .is_some_and(|operation| operation.active)
            || self.status.staged.is_empty() && !amend
        {
            return false;
        }
        self.busy = true;
        self.operation = Some(OperationState {
            kind: OperationKind::Commit,
            started: self.now,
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
            self.busy = false;
            self.operation = None;
            self.message = Some("repository operation queue is full".into());
            return false;
        }
        true
    }

    pub(in crate::app) fn send_mutation(&mut self, mutation: Mutation) {
        #[cfg(feature = "grit-read")]
        if matches!(&mutation, Mutation::RevertFile { opening_generation, .. }
            if *opening_generation != self.generation)
        {
            self.message = Some("Status changed; refresh and select the file again".into());
            return;
        }
        if self
            .operation
            .as_ref()
            .is_some_and(|operation| operation.active)
        {
            self.message =
                Some("Wait for the current operation before changing the repository".into());
            return;
        }
        self.busy = true;
        self.message = None;
        if matches!(&mutation, Mutation::Commit { .. }) {
            if let Some(operation) = &mut self.operation {
                operation.kind = OperationKind::Commit;
                operation.started = self.now;
                operation.active = true;
            } else {
                self.operation = Some(OperationState {
                    kind: OperationKind::Commit,
                    started: self.now,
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
                generation: self.generation,
                mutation,
            })
            .is_err()
        {
            self.busy = false;
            if let Some(operation) = &mut self.operation
                && operation.kind == OperationKind::Commit
            {
                operation.active = false;
            }
            self.message = Some("repository operation queue is full".into());
        }
    }

    pub(in crate::app) fn start_operation(&mut self, kind: OperationKind) -> bool {
        if self.busy
            || self
                .operation
                .as_ref()
                .is_some_and(|operation| operation.active)
        {
            return false;
        }
        self.busy = true;
        self.message = None;
        self.operation = Some(OperationState {
            kind,
            started: self.now,
            output: Vec::new(),
            drawer_open: false,
            scroll: 0,
            active: true,
            ansi_escape: false,
        });
        if self.queue_repository(Command::Operate(kind)).is_err() {
            self.busy = false;
            self.operation = None;
            self.message = Some("repository operation queue is full".into());
            return false;
        }
        true
    }

    pub(in crate::app) fn append_operation_output(&mut self, bytes: &[u8]) {
        let Some(operation) = &mut self.operation else {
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
