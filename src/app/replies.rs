//! Replies that span features: repository completions are routed to the feature that sent
//! the request; highlights and external commands are applied here.
use crate::app::update::EditTarget;
use crate::app::{App, View, diff::DiffTarget};
use crate::app::{ExternalError, ExternalReply, Highlighted, RefreshScope, SyntaxTarget};
use crate::report::error_summary;
use crate::repository::path::storage_bytes;
use crate::repository::{Completion, DiffOrigin, files::Content};

impl App {
    /// Routes a repository reply to the feature that sent its request; it returns whether
    /// the reply still applied.
    pub(super) fn complete(&mut self, completion: Completion) -> bool {
        match completion {
            Completion::Status {
                generation,
                head,
                unstaged,
                staged,
                revert,
            } => {
                let applied = self.complete_refresh(generation, unstaged, staged, revert);
                if applied {
                    self.status.head = head;
                }
                return applied;
            }
            Completion::RefreshFailed { generation, error } => {
                return self.fail_refresh(generation, &error);
            }
            Completion::Diff { request, result } => {
                return self.complete_status_diff(request, result);
            }
            Completion::History {
                generation,
                cursor,
                page,
            } => return self.complete_history_page(generation, cursor, page),
            Completion::HistorySearch {
                generation,
                query,
                ids,
            } => return self.complete_history_search(generation, &query, ids),
            Completion::Branches {
                generation,
                entries,
            } => return self.complete_branches(generation, entries),
            Completion::CommitFileDiff {
                origin: DiffOrigin::History,
                revision,
                id,
                path,
                result,
            } => return self.complete_history_diff(revision, id, path, result),
            Completion::CommitFileDiff {
                origin: DiffOrigin::FileHistory,
                revision,
                id,
                path,
                result,
            } => return self.complete_file_history_diff(revision, &id, &path, result),
            Completion::PreparedCommit { kind, message } => {
                self.complete_prepared_commit(kind, message);
            }
            Completion::PrepareCommitFailed(error) => self.fail_commit_preparation(&error),
            Completion::RewordPrepared { revision, result } => {
                return self.complete_reword_preview(revision, result);
            }
            Completion::Mutation { receipt, result } => return self.complete_mutation(receipt, result),
            Completion::OperationOutput(output) => self.append_operation_output(&output),
            Completion::OperationFinished { kind, result } => self.complete_operation(kind, result),
            Completion::Revert(event) => self.complete_revert(event),
        }
        true
    }

    pub(in crate::app) fn apply_syntax(
        &mut self,
        Highlighted { target, syntax }: Highlighted,
    ) -> bool {
        match target {
            SyntaxTarget::Status(request)
                if self.view == View::Status
                    && request.generation == self.refresh.generation
                    && let Some(loaded) = self.diff.loaded_mut()
                    && matches!(&loaded.target, DiffTarget::Status { request: current, .. } if *current == request) =>
            {
                loaded.syntax = syntax;
            }
            SyntaxTarget::History {
                generation,
                revision,
                id,
                path,
            } if self.view == View::History
                && generation == self.refresh.generation
                && let Some(loaded) = self.diff.loaded_mut()
                && loaded.commit_revision() == Some(revision)
                && loaded.commit() == Some((&id, &path)) =>
            {
                loaded.syntax = syntax;
            }
            SyntaxTarget::FileHistory {
                revision,
                id,
                path,
            } if self.file_history_is_current(revision, &id, &path) => {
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
                            editor.error = Some(error_summary(&error));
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
                    self.prepare_reword(id, message);
                }
                Ok(_) => {}
                Err(error) => {
                    self.chrome.message = Some(error_summary(&error));
                }
            },
            ExternalReply::WorktreeEdited(result) => {
                if let Err(error) = result {
                    let missing = matches!(
                        error.current_context(),
                        ExternalError::WorktreeUnavailable(_)
                    );
                    self.chrome.message = Some(error_summary(&error));
                    if missing {
                        return;
                    }
                }
                self.schedule_external_refresh(RefreshScope::Status);
            }
            ExternalReply::ReviewCopied { draft, result } => match result {
                Ok(()) => {
                    self.review.mark_exported(draft);
                    self.chrome.message = Some("Comments copied".into());
                }
                Err(error) => self.chrome.message = Some(error_summary(&error)),
            },
        }
    }
}
