use super::{
    App, Command, CommitEditor, CommitKind, Completion, ConfirmAction, Confirmation, DiffKey,
    DiffLine, DiffLineType, FALLBACK_REFRESH_INTERVAL, Focus, HunkDirection, Instant, KeyCode,
    KeyEvent, KeyModifiers, OperationKind, PageLoad, Path, PathBuf, RefreshScope, RenderMetrics,
    RepositoryEvent, Side, SyntaxTarget, UnicodeWidthStr, View, prepare_emphasis, review,
};

pub(crate) enum Message {
    Start,
    Input(Input),
    Repository(RepositoryMessage),
    Files(crate::files::Completion),
    External(ExternalReply),
    Tick,
}

pub(crate) enum Input {
    Key(KeyEvent),
    Paste(String),
    Resize,
}

pub(crate) enum RepositoryMessage {
    Completed(Completion),
    Changed(RepositoryEvent),
}

pub(crate) enum Effect {
    Repository(Command),
    Files(crate::files::Request),
    EditText {
        command: String,
        text: String,
        target: EditTarget,
    },
    EditWorktree {
        path: PathBuf,
        relative: String,
        line: Option<u32>,
    },
    CopyReview {
        command: String,
        text: String,
        draft: review::Draft,
    },
}

pub(crate) enum EditTarget {
    Note,
    Commit {
        id: String,
        previous_message: String,
    },
}

pub(crate) enum ExternalReply {
    Edited {
        target: EditTarget,
        result: crate::runtime::RuntimeResult<String>,
    },
    WorktreeEdited(crate::runtime::RuntimeResult<()>),
    ReviewCopied {
        draft: review::Draft,
        result: crate::runtime::RuntimeResult<()>,
    },
}

pub(crate) struct Update {
    pub(crate) changed: bool,
    pub(crate) effects: Vec<Effect>,
}

impl App {
    pub(crate) fn update(
        &mut self,
        message: Message,
        now: Instant,
        repository_slots: usize,
        metrics: RenderMetrics,
    ) -> Update {
        self.now = now;
        self.metrics = metrics;
        self.history.tree.window_height = metrics.history_tree_height;
        self.files.tree.window_height = metrics.files_tree_height;
        self.status.unstaged_tree.window_height = metrics.unstaged_height;
        self.status.staged_tree.window_height = metrics.staged_height;
        self.repository_slots = repository_slots;
        let changed = match message {
            Message::Start => {
                self.refresh();
                if self.view == View::History {
                    self.request_history();
                    self.request_branches();
                }
                true
            }
            Message::Input(input) => match input {
                Input::Key(key) => {
                    let dismissed = self.message.take().is_some();
                    self.handle_key(key) || dismissed
                }
                Input::Paste(text) => self.handle_paste(&text),
                Input::Resize => true,
            },
            Message::Repository(RepositoryMessage::Completed(reply)) => self.complete(reply),
            Message::Repository(RepositoryMessage::Changed(event)) => {
                match event {
                    RepositoryEvent::Status => self.schedule_external_refresh(RefreshScope::Status),
                    RepositoryEvent::History => {
                        self.schedule_external_refresh(RefreshScope::History);
                    }
                    RepositoryEvent::Failure(error) => {
                        self.message = Some(crate::errors::concise(&error));
                    }
                }
                true
            }
            Message::Files(reply) => self.complete_files(reply),
            Message::External(reply) => {
                self.complete_external(reply);
                true
            }
            Message::Tick => self.tick(),
        };
        Update {
            changed,
            effects: self.take_effects(),
        }
    }

    pub(super) fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    pub(super) fn queue_repository(&mut self, command: Command) -> Result<(), ()> {
        if self.repository_slots == 0 {
            return Err(());
        }
        self.repository_slots -= 1;
        self.effects.push(Effect::Repository(command));
        Ok(())
    }

    pub(super) fn reload_files(&mut self) {
        self.effects.push(Effect::Files(self.files.reload()));
    }

    fn complete(&mut self, completion: Completion) -> bool {
        match completion {
            Completion::Status {
                generation,
                unstaged,
                staged,
                renames,
                skipped_clean_filters,
                #[cfg(feature = "grit-read")]
                revert,
            } if generation == self.generation => {
                self.review.reconcile_renames(&renames);
                let unstaged_paths = unstaged
                    .iter()
                    .map(|item| Path::new(&item.path))
                    .collect::<Vec<_>>();
                let staged_paths = staged
                    .iter()
                    .map(|item| Path::new(&item.path))
                    .collect::<Vec<_>>();
                let tree_result = self
                    .status
                    .unstaged_tree
                    .update(&unstaged_paths)
                    .and_then(|()| self.status.staged_tree.update(&staged_paths));
                self.status.unstaged = unstaged;
                self.status.staged = staged;
                self.status.skipped_clean_filters = skipped_clean_filters;
                #[cfg(feature = "grit-read")]
                {
                    self.busy = self.grit_revert_request;
                    self.grit_revert = revert;
                    if revert != crate::repository::RevertStatus::Unmanaged
                        && self.message.as_deref() == Some(crate::repository::UNMANAGED_REVERT)
                    {
                        self.message = None;
                    }
                    if self.editor.as_ref().is_some_and(|editor| {
                        matches!(editor.kind, CommitKind::PreparedRevert { operation, .. }
                            if revert != crate::repository::RevertStatus::Owned(operation))
                    }) {
                        self.editor = None;
                        self.commit_editor_hidden = false;
                    }
                }
                #[cfg(not(feature = "grit-read"))]
                {
                    self.busy = false;
                }
                self.status_refresh_in_flight = false;
                if let Err(error) = tree_result {
                    self.message = Some(format!("failed to build status tree: {error}"));
                }
                match self.view {
                    View::Status => self.request_selected_diff(),
                    View::History if self.history.detail => {
                        self.request_history_diff();
                    }
                    _ => {}
                }
                self.flush_external_refresh();
                if self.view == View::History && self.history.generation != Some(self.generation) {
                    self.request_history();
                }
            }
            Completion::History {
                generation,
                cursor,
                page,
            } if generation == self.generation
                && self.history.generation == Some(generation)
                && self.history.page == PageLoad::Loading
                && cursor == self.history.cursor =>
            {
                self.history.page = PageLoad::Idle;
                match page {
                    Ok(page) => self.append_history_page(cursor, page),
                    Err(error) => self.message = Some(crate::errors::concise(&error)),
                }
            }
            Completion::HistorySearch {
                generation,
                query,
                ids,
            } if generation == self.generation && query == self.history.query => match ids {
                Ok(ids) => {
                    self.history.matches = ids;
                    self.history.match_index = 0;
                    self.select_history_match();
                }
                Err(error) => self.message = Some(crate::errors::concise(&error)),
            },
            Completion::Branches {
                generation,
                entries,
            } if generation == self.generation => match entries {
                Ok(entries) => {
                    let selected = self
                        .history
                        .branches
                        .get(self.history.branch_selected)
                        .map(|branch| branch.reference.clone());
                    self.history.branches = entries;
                    self.history.branch_selected = selected
                        .and_then(|reference| {
                            self.history
                                .branches
                                .iter()
                                .position(|branch| branch.reference == reference)
                        })
                        .unwrap_or(0)
                        .min(self.history.branches.len().saturating_sub(1));
                }
                Err(error) => self.message = Some(crate::errors::concise(&error)),
            },
            #[cfg(feature = "grit-read")]
            Completion::Revert(event) => self.complete_revert(event),
            #[cfg(not(feature = "grit-read"))]
            Completion::RevertPrepared { result } => {
                self.busy = false;
                match result {
                    Ok(message) => {
                        self.editor = Some(CommitEditor {
                            kind: CommitKind::Revert,
                            message,
                        });
                    }
                    Err(error) => self.message = Some(crate::errors::concise(&error)),
                }
            }
            Completion::FileHistoryDiff {
                generation,
                id,
                path,
                result,
            } => {
                return self.complete_file_history_diff(generation, &id, &path, result);
            }
            Completion::HistoryDiff {
                generation,
                id,
                path,
                result,
            } => {
                let requested =
                    self.history
                        .diff_request
                        .as_ref()
                        .is_some_and(|(current, commit, file)| {
                            *current == generation && *commit == id && *file == path
                        });
                if requested {
                    self.history.diff_request = None;
                }
                if !(requested
                    && self.view == View::History
                    && generation == self.generation
                    && self
                        .history
                        .entries
                        .get(self.history.selected)
                        .is_some_and(|entry| entry.id == id)
                    && self
                        .history
                        .tree
                        .selected_file()
                        .is_some_and(|file| file.full_path_str() == path))
                {
                    return false;
                }
                match result {
                    Ok(diff) => {
                        self.emphasis = prepare_emphasis(&diff);
                        self.diff_max_width = diff
                            .hunks
                            .iter()
                            .flat_map(|hunk| &hunk.lines)
                            .map(|line| UnicodeWidthStr::width(line.content.as_ref()))
                            .max()
                            .unwrap_or(0);
                        self.diff = Some(diff);
                        self.syntax.clear();
                        self.diff_key = Some(DiffKey {
                            path: format!("{id}:{path}"),
                            staged: false,
                        });
                        self.history.diff = Some((id, path));
                    }
                    Err(error) => {
                        self.history.diff = None;
                        self.diff = None;
                        self.diff_key = None;
                        self.message = Some(crate::errors::concise(&error));
                    }
                }
            }
            Completion::Diff {
                generation,
                key,
                diff,
                #[cfg(feature = "grit-read")]
                stage_snapshot,
                #[cfg(feature = "grit-read")]
                discard_snapshot,
            } => {
                if self.view != View::Status
                    || generation != self.generation
                    || self.selected_key().as_ref() != Some(&key)
                {
                    return false;
                }
                self.history.diff = None;
                self.diff_key = Some(key.clone());
                #[cfg(feature = "grit-read")]
                {
                    self.discard_approval =
                        discard_snapshot.map(|snapshot| crate::repository::DiscardApproval {
                            generation,
                            snapshot,
                        });
                }
                self.emphasis = prepare_emphasis(&diff);
                self.diff_max_width = diff
                    .hunks
                    .iter()
                    .flat_map(|hunk| &hunk.lines)
                    .map(|line| UnicodeWidthStr::width(line.content.as_ref()))
                    .max()
                    .unwrap_or(0);
                self.diff = Some(diff);
                #[cfg(feature = "grit-read")]
                {
                    self.stage_snapshot = stage_snapshot.map(|snapshot| (generation, snapshot));
                }
                self.syntax.clear();
                self.diff_selected = 0;
                self.diff_horizontal = 0;
                self.visual_anchor = None;
                let anchors = self
                    .diff
                    .as_ref()
                    .into_iter()
                    .flat_map(|diff| diff.hunks.iter())
                    .flat_map(|hunk| hunk.lines.iter())
                    .filter_map(|line| {
                        let (side, number) = if line.line_type == DiffLineType::Delete {
                            (Side::Old, line.position.old_lineno)
                        } else {
                            (Side::New, line.position.new_lineno)
                        };
                        number.map(|number| (side, number, line.content.to_string()))
                    })
                    .collect::<Vec<_>>();
                if anchors.is_empty() {
                    self.review.mark_content_unavailable(&key.path);
                } else {
                    self.review.reconcile(&key.path, generation, &anchors);
                }
            }
            Completion::DiffSyntax { target, syntax } => match target {
                SyntaxTarget::Status { generation, key }
                    if self.view == View::Status
                        && generation == self.generation
                        && self.diff_key.as_ref() == Some(&key) =>
                {
                    self.syntax = syntax;
                }
                SyntaxTarget::History {
                    generation,
                    id,
                    path,
                } if self.view == View::History
                    && generation == self.generation
                    && self
                        .history
                        .diff
                        .as_ref()
                        .is_some_and(|current| current.0 == id && current.1 == path) =>
                {
                    self.syntax = syntax;
                }
                SyntaxTarget::FileHistory {
                    generation,
                    id,
                    path,
                } if self.files.request.mode == crate::files::Mode::History
                    && generation == self.files.history_diff_revision
                    && self.files.path.as_deref() == Some(path.as_str())
                    && matches!(&self.files.content, crate::files::Content::History(entries)
                            if entries.get(self.files.history_selected).is_some_and(|entry| entry.id == id)) =>
                {
                    self.files.history_syntax = syntax;
                }
                _ => return false,
            },
            Completion::DiffUnavailable {
                generation,
                key,
                error,
            } => {
                if self.view != View::Status
                    || generation != self.generation
                    || self.selected_key().as_ref() != Some(&key)
                {
                    return false;
                }
                self.review.mark_content_unavailable(&key.path);
                self.diff = None;
                #[cfg(feature = "grit-read")]
                {
                    self.discard_approval = None;
                }
                self.syntax.clear();
                self.message = Some(crate::errors::concise(&error));
            }
            Completion::PreparedCommit {
                kind,
                message,
                warning,
            } => {
                self.busy = false;
                if let Some(operation) = &mut self.operation
                    && operation.kind == OperationKind::Commit
                {
                    operation.active = false;
                }
                self.message = warning;
                self.commit_editor_hidden = false;
                self.editor = Some(CommitEditor { kind, message });
            }
            Completion::PrepareCommitFailed(error) => {
                let message = crate::errors::concise(&error);
                self.busy = false;
                self.commit_editor_hidden = false;
                if let Some(operation) = &mut self.operation
                    && operation.kind == OperationKind::Commit
                {
                    operation.active = false;
                }
                self.append_operation_output(format!("{message}\n").as_bytes());
                self.message = Some(message);
            }
            Completion::RewordPrepared(result) => {
                self.busy = false;
                match result {
                    Ok(preview) => {
                        self.confirmation = Some(Confirmation {
                            title: "Rewrite history",
                            prompt: preview.prompt,
                            action: ConfirmAction::Reword {
                                preview: preview.id,
                            },
                        });
                    }
                    Err(error) => self.message = Some(crate::errors::concise(&error)),
                }
            }
            Completion::Mutation { result, reworded } => {
                self.busy = false;
                if result.is_ok()
                    && let Some(id) = reworded
                {
                    self.review.mark_commit_stale(&id);
                    self.history.restore = None;
                    self.history.reword_index = Some(self.history.selected);
                }
                self.message = result.err().as_ref().map(crate::errors::concise);
                self.refresh();
                if self.view == View::History {
                    self.request_history();
                    self.request_branches();
                }
            }
            #[cfg(feature = "grit-read")]
            Completion::PushPrepared(result) => {
                self.busy = self.status_refresh_in_flight;
                self.operation = None;
                match result {
                    Ok(preview) if self.confirmation.is_none() => {
                        self.confirmation = Some(Confirmation {
                            title: "Confirm push",
                            prompt: format!(
                                "Push {} to {} on {} (non-force)?",
                                preview.short_oid,
                                preview.destination.escape_default(),
                                preview.remote.escape_default()
                            ),
                            action: ConfirmAction::ApprovePush(preview.token),
                        });
                    }
                    Ok(preview) => {
                        let _ = self.queue_repository(Command::DiscardPush(preview.token));
                    }
                    Err(reason) => self.message = Some(reason.message().into()),
                }
            }
            #[cfg(feature = "grit-read")]
            Completion::PushFinished(result) => {
                self.busy = self.status_refresh_in_flight;
                if let Some(operation) = &mut self.operation
                    && operation.kind == OperationKind::Push
                {
                    operation.active = false;
                }
                let summary = result.message();
                self.append_operation_output(format!("{summary}\n").as_bytes());
                self.refresh();
                self.message = Some(summary.into());
            }
            Completion::OperationOutput(output) => self.append_operation_output(&output),
            Completion::OperationFinished { kind, result } => {
                if kind == OperationKind::Commit {
                    self.commit_editor_hidden = false;
                }
                let refresh_history = kind == OperationKind::Commit && result.is_ok();
                self.busy = false;
                if let Some(operation) = &mut self.operation
                    && operation.kind == kind
                {
                    operation.active = false;
                    if let Err(error) = &result {
                        if kind != OperationKind::Commit {
                            operation.drawer_open = true;
                        }
                        self.message = Some(crate::errors::concise(error));
                    }
                    if kind == OperationKind::Commit && result.is_ok() {
                        #[cfg(feature = "grit-read")]
                        if self.editor.as_ref().is_some_and(|editor| {
                            matches!(editor.kind, CommitKind::PreparedRevert { .. })
                        }) {
                            self.grit_revert = crate::repository::RevertStatus::None;
                        }
                        self.editor = None;
                    }
                }
                let summary = match result {
                    Ok(()) => format!("{} finished\n", kind.label()),
                    Err(error) => format!(
                        "{} failed: {}\n",
                        kind.label(),
                        crate::errors::concise(&error)
                    ),
                };
                self.append_operation_output(summary.as_bytes());
                self.refresh();
                if refresh_history {
                    self.request_history();
                }
            }
            Completion::RefreshFailed { generation, error } if generation == self.generation => {
                #[cfg(feature = "grit-read")]
                {
                    self.busy = self.grit_revert_request;
                }
                #[cfg(not(feature = "grit-read"))]
                {
                    self.busy = false;
                }
                self.status_refresh_in_flight = false;
                self.message = Some(crate::errors::concise(&error));
                self.flush_external_refresh();
            }
            Completion::Status { .. }
            | Completion::History { .. }
            | Completion::HistorySearch { .. }
            | Completion::Branches { .. }
            | Completion::RefreshFailed { .. } => return false,
        }
        true
    }

    #[cfg(feature = "grit-read")]
    fn complete_revert(&mut self, event: crate::repository::RevertEvent) {
        use crate::repository::{RevertEvent, RevertStatus};
        if let RevertEvent::Warning(warning) = event {
            self.append_operation_output(format!("{warning}\n").as_bytes());
            self.message = Some(warning);
            return;
        }
        self.grit_revert_request = false;
        self.busy = self.status_refresh_in_flight;
        if let Some(operation) = &mut self.operation
            && operation.kind == OperationKind::Commit
        {
            operation.active = false;
        }
        match event {
            RevertEvent::Preview(Ok(preview)) => {
                self.confirmation = Some(Confirmation {
                    title: preview.title,
                    prompt: preview.prompt,
                    action: ConfirmAction::ApproveRevert(preview.id),
                });
            }
            RevertEvent::Prepared(Ok(prepared)) => {
                self.grit_revert = RevertStatus::Owned(prepared.operation);
                self.view = View::Status;
                self.status.focus = Focus::Unstaged;
                self.diff_fullscreen = false;
                match prepared.editor {
                    Some(result) => self.open_revert_editor(result),
                    None => self.message = Some(
                        "Revert has conflicts. Resolve and stage each file · c continue · A abort"
                            .into(),
                    ),
                }
                self.refresh();
            }
            RevertEvent::Editor(result) => {
                self.open_revert_editor(result);
                self.refresh();
            }
            RevertEvent::Aborted(Ok(warning)) => {
                self.grit_revert = RevertStatus::None;
                self.editor = None;
                self.commit_editor_hidden = false;
                self.message = Some(warning.unwrap_or_else(|| "Revert aborted".into()));
                self.refresh();
            }
            RevertEvent::Prepared(Err(error))
            | RevertEvent::Preview(Err(error))
            | RevertEvent::Aborted(Err(error)) => {
                self.message = Some(crate::errors::concise(&error));
                self.refresh();
            }
            RevertEvent::Warning(_) => (),
        }
    }

    #[cfg(feature = "grit-read")]
    fn open_revert_editor(
        &mut self,
        result: crate::repository::RepositoryResult<crate::repository::RevertEditor>,
    ) {
        match result {
            Ok(prepared) => {
                self.editor = Some(CommitEditor {
                    kind: prepared.kind,
                    message: prepared.message,
                });
                self.message = prepared.warning;
                self.commit_editor_hidden = false;
            }
            Err(error) => self.message = Some(crate::errors::concise(&error)),
        }
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent) -> bool {
        if self.confirmation.is_some() {
            return self.handle_confirmation_key(key);
        }
        if self.note_chooser.is_some() {
            return self.handle_note_chooser_key(key);
        }
        if self.history.input.is_some() {
            return self.handle_history_input_key(key);
        }
        if self.history.actions.is_some() {
            return self.handle_history_action_key(key);
        }
        if self.note_editor.is_some() {
            return self.handle_note_editor_key(key);
        }
        if self.editor.is_some() && !self.commit_editor_hidden && !self.help_open {
            return self.handle_editor_key(key);
        }
        if self.help_open {
            return self.handle_help_key(key);
        }
        if self.discard_confirmation {
            match key.code {
                KeyCode::Char('y') | KeyCode::Enter => self.quit = true,
                KeyCode::Char('n') | KeyCode::Esc => self.discard_confirmation = false,
                _ => return false,
            }
            return true;
        }
        if key.code == KeyCode::Char('?') {
            self.preview_prefix = None;
            self.pending_note_navigation = None;
            self.help_open = true;
            self.help_scroll = 0;
            return true;
        }
        if let Some(handled) = self.handle_preview_shortcut(key) {
            return handled;
        }
        if let Some(handled) = self.handle_note_shortcut(key) {
            return handled;
        }
        if key.code == KeyCode::Char('r') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.review.redo();
            return true;
        }
        if key.code == KeyCode::Char('O') {
            return self.operation.as_mut().is_some_and(|operation| {
                operation.drawer_open = !operation.drawer_open;
                true
            });
        }
        if matches!(key.code, KeyCode::Char('[' | ']'))
            && let Some(operation) = &mut self.operation
            && operation.drawer_open
        {
            operation.scroll = if key.code == KeyCode::Char('[') {
                operation.scroll.saturating_sub(1)
            } else {
                operation.scroll.saturating_add(1)
            };
            return true;
        }

        if key.code == KeyCode::Char('q') {
            if self
                .operation
                .as_ref()
                .is_some_and(|operation| operation.active)
            {
                self.message = Some("Operation still running · O show output".into());
                return true;
            }
            if self.review.dirty() {
                self.discard_confirmation = true;
                self.message = Some("Discard review draft? y/Enter confirm  n/Esc cancel".into());
                return true;
            }
            self.quit = true;
            return false;
        }
        if let Some(view) = match key.code {
            KeyCode::Char('1') => Some(View::Status),
            KeyCode::Char('2') => Some(View::History),
            KeyCode::Char('3') => Some(View::Files),
            _ => None,
        } {
            let changed = self.view != view;
            self.view = view;
            if changed {
                self.diff_fullscreen = false;
                self.visual_anchor = None;
                self.files.visual = None;
                self.pending_g = false;
                self.files.pending_g = false;
                self.active_note = None;
                self.pending_note_delete = false;
                self.pending_note_navigation = None;
                self.preview_prefix = None;
                match view {
                    View::Files => self.reload_files(),
                    View::Status => self.request_selected_diff(),
                    View::History => {
                        self.request_history_diff();
                        self.request_branches();
                    }
                    View::Worktrees => {}
                }
            }
            if view == View::History
                && (self.history.generation != Some(self.generation)
                    || (self.history.entries.is_empty() && self.history.page != PageLoad::Loading))
            {
                self.request_history();
            }
            return changed;
        }
        if self.view == View::History {
            return self.handle_history_key(key);
        }
        if self.view == View::Files {
            return self.handle_files_key(key);
        }
        if self.view != View::Status {
            return false;
        }
        let handled = match key.code {
            KeyCode::Char('w') => {
                self.status.focus = match self.status.focus {
                    Focus::Unstaged => Focus::Staged,
                    Focus::Staged | Focus::Diff => Focus::Unstaged,
                };
                self.request_selected_diff();
                true
            }
            KeyCode::Char('h') if self.status.focus != Focus::Diff => self.move_tree_left(),
            KeyCode::Char('l') if self.status.focus != Focus::Diff => {
                if self.move_tree_right() {
                    true
                } else {
                    self.enter_diff(self.status.focus == Focus::Staged)
                }
            }
            KeyCode::Char('h') if self.status.focus == Focus::Diff => {
                let old = self.diff_horizontal;
                self.diff_horizontal = self.diff_horizontal.saturating_sub(4);
                old != self.diff_horizontal
            }
            KeyCode::Char('l') if self.status.focus == Focus::Diff && !self.diff_fullscreen => {
                self.diff_fullscreen = true;
                true
            }
            KeyCode::Char('l') if self.status.focus == Focus::Diff => {
                let old = self.diff_horizontal;
                self.diff_horizontal = self
                    .diff_horizontal
                    .saturating_add(4)
                    .min(u16::try_from(self.diff_max_width).unwrap_or(u16::MAX));
                old != self.diff_horizontal
            }
            KeyCode::Tab => match self.status.focus {
                Focus::Staged => self.enter_diff(true),
                Focus::Unstaged => {
                    self.status.focus = Focus::Staged;
                    self.request_selected_diff();
                    true
                }
                Focus::Diff => {
                    self.status.focus = Focus::Unstaged;
                    self.request_selected_diff();
                    true
                }
            },
            KeyCode::BackTab => match self.status.focus {
                Focus::Unstaged => self.enter_diff(false),
                Focus::Staged => {
                    self.status.focus = Focus::Unstaged;
                    self.request_selected_diff();
                    true
                }
                Focus::Diff => {
                    self.status.focus = Focus::Staged;
                    self.request_selected_diff();
                    true
                }
            },
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::PageDown => self.move_selection(10),
            KeyCode::PageUp => self.move_selection(-10),
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.move_selection(10)
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.move_selection(-10)
            }
            KeyCode::Char('G') => self.move_to_end(),
            KeyCode::Char('g') => {
                if self.pending_g {
                    self.move_to_start();
                    self.pending_g = false;
                } else {
                    self.pending_g = true;
                }
                true
            }
            KeyCode::Char('n') => self.open_note(false),
            KeyCode::Char('N') => self.open_note(true),
            KeyCode::Char('C') => self.open_file_note(),
            KeyCode::Char('v') if self.status.focus == Focus::Diff => {
                self.visual_anchor = self.visual_anchor.xor(Some(self.diff_selected));
                true
            }
            KeyCode::Char('e') => self.edit_selected_note(),
            KeyCode::Char('E') => self.edit_note_externally(),
            KeyCode::Char('u') => {
                self.review.undo();
                true
            }
            KeyCode::Char('y') => self.copy_review(),
            KeyCode::Enter => self.stage_selected(),
            KeyCode::Char('r') => self.confirm_revert(),
            #[cfg(feature = "grit-read")]
            KeyCode::Char('c') if self.grit_revert != crate::repository::RevertStatus::None => {
                self.prepare_commit(false)
            }
            #[cfg(feature = "grit-read")]
            KeyCode::Char('A') => match self.grit_revert {
                crate::repository::RevertStatus::Owned(operation) => self
                    .request_revert(crate::repository::RevertCommand::PreviewAbort { operation }),
                crate::repository::RevertStatus::Unmanaged => {
                    self.message = Some(crate::repository::UNMANAGED_REVERT.into());
                    true
                }
                crate::repository::RevertStatus::None => false,
            },
            KeyCode::Char('c') if self.status.focus == Focus::Staged => self.prepare_commit(false),
            KeyCode::Char('a') => self.stage_all(),
            KeyCode::Char('f') => self.start_operation(OperationKind::Fetch),
            KeyCode::Char('p') => self.start_operation(OperationKind::Push),
            KeyCode::Char('o') => self.open_selected_file(),
            KeyCode::Char('[') => self.operation.as_mut().is_some_and(|operation| {
                operation.scroll = operation.scroll.saturating_sub(1);
                true
            }),
            KeyCode::Char(']') => self.operation.as_mut().is_some_and(|operation| {
                operation.scroll = operation.scroll.saturating_add(1);
                true
            }),
            KeyCode::Esc if self.status.focus == Focus::Diff => {
                self.diff_fullscreen = false;
                self.status.focus = if self.diff_staged {
                    Focus::Staged
                } else {
                    Focus::Unstaged
                };
                true
            }
            KeyCode::Char('R') => {
                self.refresh();
                true
            }
            KeyCode::Char('<') => {
                self.status_pane_percent = self.status_pane_percent.saturating_sub(2).max(20);
                true
            }
            KeyCode::Char('>') => {
                self.status_pane_percent = (self.status_pane_percent + 2).min(45);
                true
            }
            _ => false,
        };
        if key.code != KeyCode::Char('g') {
            self.pending_g = false;
        }
        handled
    }

    pub(super) fn move_diff_selection(&mut self, amount: isize) -> bool {
        let old = self.diff_selected;
        self.diff_selected = self
            .diff_selected
            .saturating_add_signed(amount)
            .min(self.diff_len().saturating_sub(1));
        old != self.diff_selected
    }

    fn complete_external(&mut self, reply: ExternalReply) {
        match reply {
            ExternalReply::Edited {
                target: EditTarget::Note,
                result,
            } => {
                if let Some(editor) = &mut self.note_editor {
                    match result {
                        Ok(text) => {
                            editor.cursor = text.len();
                            editor.text = text;
                            editor.error = None;
                        }
                        Err(error) => {
                            editor.error = Some(format!("External editor failed: {error:#}"));
                        }
                    }
                }
            }
            ExternalReply::Edited {
                target:
                    EditTarget::Commit {
                        id,
                        previous_message,
                    },
                result,
            } => match result {
                Ok(message) if message.trim().is_empty() => {
                    self.message = Some("commit message is empty".into());
                }
                Ok(message) if message.trim_end() != previous_message.trim_end() => {
                    self.busy = true;
                    if self
                        .queue_repository(Command::PrepareReword { id, message })
                        .is_err()
                    {
                        self.busy = false;
                        self.message = Some("repository operation queue is full".into());
                    }
                }
                Ok(_) => {}
                Err(error) => self.message = Some(format!("external editor failed: {error:#}")),
            },
            ExternalReply::WorktreeEdited(result) => {
                if let Err(error) = result {
                    let missing = matches!(
                        error.current_context(),
                        crate::runtime::RuntimeError::WorktreeUnavailable(_)
                    );
                    self.message = Some(if missing {
                        error.format_current_context().to_string()
                    } else {
                        format!("Helix failed: {error:#}")
                    });
                    if missing {
                        return;
                    }
                }
                self.schedule_external_refresh(RefreshScope::Status);
            }
            ExternalReply::ReviewCopied { draft, result } => match result {
                Ok(()) => {
                    self.review.mark_exported(draft);
                    self.message = Some("Review copied".into());
                }
                Err(error) => self.message = Some(error.to_string()),
            },
        }
    }

    pub(super) fn copy_review(&mut self) -> bool {
        let text = match review::markdown(&self.review.draft) {
            Ok(text) => text,
            Err(error) => {
                self.message = Some(error.to_string());
                return true;
            }
        };
        self.effects.push(Effect::CopyReview {
            command: self.clipboard.clone(),
            text,
            draft: self.review.draft.clone(),
        });
        true
    }

    pub(super) fn refresh(&mut self) {
        self.last_fallback_refresh = self.now;
        self.diff = None;
        self.diff_key = None;
        #[cfg(feature = "grit-read")]
        {
            self.discard_approval = None;
        }
        self.request_status_refresh();
    }

    pub(super) fn request_status_refresh(&mut self) -> bool {
        if self.view == View::Files {
            self.reload_files();
        }
        self.generation = self.generation.wrapping_add(1);
        if self.history.page == PageLoad::Loading {
            self.history.page = PageLoad::Idle;
        }
        if self
            .queue_repository(Command::Refresh {
                generation: self.generation,
            })
            .is_ok()
        {
            self.busy = true;
            self.status_refresh_in_flight = true;
            true
        } else {
            self.message = Some("repository operation queue is full".into());
            false
        }
    }

    pub(super) fn schedule_external_refresh(&mut self, refresh: RefreshScope) {
        self.pending_refresh.merge(refresh);
        self.flush_external_refresh();
    }

    fn flush_external_refresh(&mut self) {
        if self.status_refresh_in_flight || matches!(self.pending_refresh, RefreshScope::None) {
            return;
        }
        let refresh = std::mem::take(&mut self.pending_refresh);
        let refresh_history = matches!(refresh, RefreshScope::History)
            && (self.view == View::History || !self.history.entries.is_empty());
        if self.request_status_refresh() {
            if refresh_history {
                self.request_history();
            }
            // The refresh advances the generation and can obsolete a branch
            // list already requested by the checkout completion.
            if self.history.branches_open {
                self.request_branches();
            }
        } else if !self.status_refresh_in_flight {
            self.pending_refresh.merge(refresh);
        }
    }

    pub(super) fn open_selected_file(&mut self) -> bool {
        let key = if self.view == View::History {
            self.diff_key.clone()
        } else {
            self.selected_key()
        };
        let Some(key) = key else {
            return false;
        };
        let worktree_path = if self.view == View::History {
            self.history
                .diff
                .as_ref()
                .map_or(key.path.as_str(), |(_, path)| path.as_str())
        } else {
            &key.path
        };
        let (path, relative) = if self.view == View::Status {
            crate::repository::status_worktree_path(&self.root, worktree_path)
        } else {
            (self.root.join(worktree_path), worktree_path.to_owned())
        };
        let line = if self.view == View::History || self.status.focus == Focus::Diff {
            self.selected_line_with_hunk()
                .and_then(|(line, _)| line.position.new_lineno)
        } else {
            None
        };
        self.effects.push(Effect::EditWorktree {
            path,
            relative,
            line,
        });
        true
    }

    pub(super) fn move_to_hunk(&mut self, direction: HunkDirection) -> bool {
        let Some(diff) = &self.diff else {
            return false;
        };
        let mut headers = diff
            .hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .enumerate()
            .filter_map(|(index, line)| (line.line_type == DiffLineType::Header).then_some(index));
        let target = match direction {
            HunkDirection::Previous => headers.filter(|&index| index < self.diff_selected).last(),
            HunkDirection::Next => headers.find(|&index| index > self.diff_selected),
        };
        let Some(target) = target else {
            return false;
        };
        self.diff_selected = target;
        true
    }

    pub(super) fn selected_line_with_hunk(&self) -> Option<(&DiffLine, usize)> {
        self.line_at(self.diff_selected)
    }

    pub(super) fn line_at(&self, index: usize) -> Option<(&DiffLine, usize)> {
        let mut current = 0;
        for (hunk, h) in self.diff.as_ref()?.hunks.iter().enumerate() {
            for line in &h.lines {
                if current == index {
                    return Some((line, hunk));
                }
                current += 1;
            }
        }
        None
    }

    pub fn tick(&mut self) -> bool {
        let operation_active = self
            .operation
            .as_ref()
            .is_some_and(|operation| operation.active);
        let fallback_due =
            self.now.duration_since(self.last_fallback_refresh) >= FALLBACK_REFRESH_INTERVAL;
        if fallback_due {
            self.last_fallback_refresh = self.now;
            self.schedule_external_refresh(RefreshScope::History);
        }
        operation_active || fallback_due
    }

    pub(super) fn diff_len(&self) -> usize {
        self.diff.as_ref().map_or(0, |diff| diff.lines)
    }
}
