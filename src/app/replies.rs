//! Replies that span features: repository completions are routed to the feature that sent
//! the request; highlights and external commands are applied here.
use crate::app::update::EditTarget;
use crate::app::{App, View};
use crate::app::{ExternalError, ExternalReply, Highlighted, RefreshScope, SyntaxTarget};
use crate::report::error_summary;
use crate::repository::{Command, Completion, DiffOrigin, files::Content};
use grit_lib::repo_relpath::storage_bytes;

impl App {
    /// Routes a repository reply to the feature that sent its request; it returns whether
    /// the reply still applied.
    pub(super) fn complete(&mut self, completion: Completion) -> bool {
        match completion {
            Completion::Status {
                generation,
                unstaged,
                staged,
                renames,
                revert,
            } => return self.complete_refresh(generation, unstaged, staged, &renames, revert),
            Completion::RefreshFailed { generation, error } => {
                return self.fail_refresh(generation, &error);
            }
            Completion::Diff {
                generation,
                key,
                result,
            } => return self.complete_status_diff(generation, key, result),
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
            Completion::RewordPrepared(result) => self.complete_reword_preview(result),
            Completion::Mutation { result, reworded } => self.complete_mutation(result, reworded),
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
            } if self.files.request.mode == crate::repository::files::Mode::History
                && generation == self.files.history_diff_revision
                && self.files.path.as_deref() == Some(path.as_str())
                && matches!(&self.files.content, crate::repository::files::Content::History(entries)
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
                    // The preview only reads; a full queue is reported by `queue_repository`.
                    let _ = self.queue_repository(Command::PrepareReword { id, message });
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
                    self.chrome.message = Some("Review copied".into());
                }
                Err(error) => self.chrome.message = Some(error_summary(&error)),
            },
        }
    }
}
