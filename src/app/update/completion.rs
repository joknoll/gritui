use super::RefreshScope;
use super::{EditTarget, Effect, ExternalReply, Highlighted, SyntaxTarget};
use crate::app::{
    App, View, diff,
    history::PageLoad,
    operations::{CommitEditor, ConfirmAction, Confirmation},
    review::Side,
    status::Focus,
};
use crate::error_summary::error_summary;
use crate::path_tree::Expansion;
use crate::{
    path_label::stored_path_label,
    repository::{
        Command, Completion, DiffKey, DiffLineType, OperationKind, tracked_file::Content,
    },
};
use grit_lib::repo_relpath::storage_bytes;
use unicode_width::UnicodeWidthStr;

impl App {
    pub(super) fn complete(&mut self, completion: Completion) -> bool {
        match completion {
            Completion::Status {
                generation,
                unstaged,
                staged,
                renames,
                revert,
            } if generation == self.refresh.generation => {
                self.review.reconcile_renames(&renames);
                let entries = |items: Vec<crate::repository::StatusItem>| {
                    items
                        .into_iter()
                        .map(|item| (storage_bytes(&item.path).into_owned(), item.status))
                };
                self.status
                    .unstaged_tree
                    .replace(entries(unstaged), Expansion::Expanded);
                self.status
                    .staged_tree
                    .replace(entries(staged), Expansion::Expanded);
                {
                    self.operations.busy = self.operations.revert_request;
                    self.operations.revert = revert;
                    if revert != crate::repository::RevertStatus::Unmanaged
                        && self.chrome.message.as_deref()
                            == Some(crate::repository::UNMANAGED_REVERT)
                    {
                        self.chrome.message = None;
                    }
                }
                self.refresh.status_in_flight = false;
                match self.view {
                    View::Status => self.request_selected_diff(),
                    View::History if self.history.detail => {
                        self.request_history_diff();
                    }
                    _ => {}
                }
                self.flush_external_refresh();
                if self.view == View::History
                    && self.history.generation != Some(self.refresh.generation)
                {
                    self.request_history();
                }
            }
            Completion::History {
                generation,
                cursor,
                page,
            } if generation == self.refresh.generation
                && self.history.generation == Some(generation)
                && self.history.page == PageLoad::Loading
                && cursor == self.history.cursor =>
            {
                self.history.page = PageLoad::Idle;
                match page {
                    Ok(page) => self.append_history_page(cursor, page),
                    Err(error) => self.chrome.message = Some(error_summary(&error)),
                }
            }
            Completion::HistorySearch {
                generation,
                query,
                ids,
            } if generation == self.refresh.generation && query == self.history.query => {
                match ids {
                    Ok(ids) => {
                        self.history.matches = ids;
                        self.history.match_index = 0;
                        self.select_history_match();
                    }
                    Err(error) => self.chrome.message = Some(error_summary(&error)),
                }
            }
            Completion::Branches {
                generation,
                entries,
            } if generation == self.refresh.generation => match entries {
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
                Err(error) => self.chrome.message = Some(error_summary(&error)),
            },
            Completion::Revert(event) => self.complete_revert(event),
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
                    && generation == self.refresh.generation
                    && self
                        .history
                        .entries
                        .get(self.history.selected)
                        .is_some_and(|entry| entry.id == id)
                    && self
                        .history
                        .tree
                        .selected_file()
                        .is_some_and(|(file, _)| file == storage_bytes(&path).as_ref()))
                {
                    return false;
                }
                match result {
                    Ok(diff) => {
                        self.diff.emphasis = diff::prepare_emphasis(&diff);
                        self.diff.max_width = diff
                            .hunks
                            .iter()
                            .flat_map(|hunk| &hunk.lines)
                            .map(|line| UnicodeWidthStr::width(line.content.as_ref()))
                            .max()
                            .unwrap_or(0);
                        self.context
                            .effects
                            .push(Effect::Highlight(diff::syntax_job(
                                SyntaxTarget::History {
                                    generation,
                                    id: id.clone(),
                                    path: path.clone(),
                                },
                                &path,
                                &diff,
                            )));
                        self.diff.file = Some(diff);
                        self.diff.syntax.clear();
                        self.diff.key = Some(DiffKey {
                            path: format!("{id}:{path}"),
                            staged: false,
                        });
                        self.history.diff = Some((id, path));
                    }
                    Err(error) => {
                        self.history.diff = None;
                        self.diff.file = None;
                        self.diff.key = None;
                        self.chrome.message = Some(error_summary(&error));
                    }
                }
            }
            Completion::Diff {
                generation,
                key,
                diff,
                stage_snapshot,
                discard_snapshot,
            } => {
                if self.view != View::Status
                    || generation != self.refresh.generation
                    || self.selected_key().as_ref() != Some(&key)
                {
                    return false;
                }
                self.history.diff = None;
                self.diff.key = Some(key.clone());
                {
                    self.diff.discard_approval =
                        discard_snapshot.map(|snapshot| crate::repository::DiscardApproval {
                            generation,
                            snapshot,
                        });
                }
                self.diff.emphasis = diff::prepare_emphasis(&diff);
                self.diff.max_width = diff
                    .hunks
                    .iter()
                    .flat_map(|hunk| &hunk.lines)
                    .map(|line| UnicodeWidthStr::width(line.content.as_ref()))
                    .max()
                    .unwrap_or(0);
                self.context
                    .effects
                    .push(Effect::Highlight(diff::syntax_job(
                        SyntaxTarget::Status {
                            generation,
                            key: key.clone(),
                        },
                        &stored_path_label(&key.path),
                        &diff,
                    )));
                self.diff.file = Some(diff);
                self.diff.stage_snapshot = stage_snapshot.map(|snapshot| (generation, snapshot));
                self.diff.syntax.clear();
                self.diff.selected = 0;
                self.diff.horizontal = 0;
                self.diff.visual_anchor = None;
                let anchors = self
                    .diff
                    .file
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
            Completion::DiffUnavailable {
                generation,
                key,
                error,
            } => {
                if self.view != View::Status
                    || generation != self.refresh.generation
                    || self.selected_key().as_ref() != Some(&key)
                {
                    return false;
                }
                self.review.mark_content_unavailable(&key.path);
                self.diff.file = None;
                {
                    self.diff.discard_approval = None;
                }
                self.diff.syntax.clear();
                self.chrome.message = Some(error_summary(&error));
            }
            Completion::PreparedCommit { kind, message } => {
                self.operations.busy = false;
                if let Some(operation) = &mut self.operations.current
                    && operation.kind == OperationKind::Commit
                {
                    operation.active = false;
                }
                self.chrome.message = None;
                self.operations.commit_editor_hidden = false;
                self.operations.commit_editor = Some(CommitEditor { kind, message });
            }
            Completion::PrepareCommitFailed(error) => {
                let message = error_summary(&error);
                self.operations.busy = false;
                self.operations.commit_editor_hidden = false;
                if let Some(operation) = &mut self.operations.current
                    && operation.kind == OperationKind::Commit
                {
                    operation.active = false;
                }
                self.append_operation_output(format!("{message}\n").as_bytes());
                self.chrome.message = Some(message);
            }
            Completion::RewordPrepared(result) => {
                self.operations.busy = false;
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
            Completion::Mutation { result, reworded } => {
                self.operations.busy = false;
                if result.is_ok()
                    && let Some(id) = reworded
                {
                    self.review.mark_commit_stale(&id);
                    self.history.restore = None;
                    self.history.reword_index = Some(self.history.selected);
                }
                self.chrome.message = result
                    .err()
                    .as_ref()
                    .map(crate::error_summary::error_summary);
                self.reload();
                if self.view == View::History {
                    self.request_history();
                    self.request_branches();
                }
            }
            Completion::OperationOutput(output) => self.append_operation_output(&output),
            Completion::OperationFinished { kind, result } => {
                if kind == OperationKind::Commit {
                    self.operations.commit_editor_hidden = false;
                }
                let refresh_history = kind == OperationKind::Commit && result.is_ok();
                self.operations.busy = false;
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
            Completion::RefreshFailed { generation, error }
                if generation == self.refresh.generation =>
            {
                {
                    self.operations.busy = self.operations.revert_request;
                }
                self.refresh.status_in_flight = false;
                self.chrome.message = Some(error_summary(&error));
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

    pub(in crate::app) fn apply_syntax(
        &mut self,
        Highlighted { target, syntax }: Highlighted,
    ) -> bool {
        match target {
            SyntaxTarget::Status { generation, key }
                if self.view == View::Status
                    && generation == self.refresh.generation
                    && self.diff.key.as_ref() == Some(&key) =>
            {
                self.diff.syntax = syntax;
            }
            SyntaxTarget::History {
                generation,
                id,
                path,
            } if self.view == View::History
                && generation == self.refresh.generation
                && self
                    .history
                    .diff
                    .as_ref()
                    .is_some_and(|current| current.0 == id && current.1 == path) =>
            {
                self.diff.syntax = syntax;
            }
            SyntaxTarget::FileHistory {
                generation,
                id,
                path,
            } if self.files.request.mode == crate::repository::tracked_file::Mode::History
                && generation == self.files.history_diff_revision
                && self.files.path.as_deref() == Some(path.as_str())
                && matches!(&self.files.content, crate::repository::tracked_file::Content::History(entries)
                        if entries.get(self.files.history_selected).is_some_and(|entry| entry.id == id)) =>
            {
                self.files.history_syntax = syntax;
            }
            SyntaxTarget::Source {
                request,
                path,
                snapshot,
            } if request == self.files.request
                && self
                    .files
                    .path
                    .as_deref()
                    .is_some_and(|current| storage_bytes(current).as_ref() == path)
                && matches!(&self.files.content, Content::Source(source) if source.snapshot == snapshot) =>
            {
                self.files.syntax = syntax;
            }
            _ => return false,
        }
        true
    }

    fn complete_revert(&mut self, event: crate::repository::RevertEvent) {
        use crate::repository::{RevertEvent, RevertStatus};
        self.operations.revert_request = false;
        self.operations.busy = self.refresh.status_in_flight;
        if let Some(operation) = &mut self.operations.current
            && operation.kind == OperationKind::Commit
        {
            operation.active = false;
        }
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

    pub(super) fn complete_external(&mut self, reply: ExternalReply) {
        match reply {
            ExternalReply::Edited {
                target: EditTarget::Note,
                result,
            } => {
                if let Some(editor) = &mut self.notes.editor {
                    match result {
                        Ok(text) => {
                            editor.cursor = text.len();
                            editor.text = text;
                            editor.error = None;
                        }
                        Err(error) => {
                            editor.error =
                                Some(format!("External editor failed: {}", error_summary(&error)));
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
                    self.chrome.message = Some("commit message is empty".into());
                }
                Ok(message) if message.trim_end() != previous_message.trim_end() => {
                    self.operations.busy = true;
                    if self
                        .queue_repository(Command::PrepareReword { id, message })
                        .is_err()
                    {
                        self.operations.busy = false;
                        self.chrome.message = Some("repository operation queue is full".into());
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    self.chrome.message =
                        Some(format!("external editor failed: {}", error_summary(&error)));
                }
            },
            ExternalReply::WorktreeEdited(result) => {
                if let Err(error) = result {
                    let missing = matches!(
                        error.current_context(),
                        crate::runtime::RuntimeError::WorktreeUnavailable(_)
                    );
                    self.chrome.message = Some(if missing {
                        error.format_current_context().to_string()
                    } else {
                        format!("editor failed: {}", error_summary(&error))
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
                    self.chrome.message = Some("Review copied".into());
                }
                Err(error) => self.chrome.message = Some(error_summary(&error)),
            },
        }
    }
}
