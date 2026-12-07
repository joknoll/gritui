//! Replies that span features: repository completions are routed to the feature that sent
//! the request; highlights and external commands are applied here.
use crate::app::chrome::Notice;
use crate::app::update::EditTarget;
use crate::app::{ExternalError, ExternalReply, Highlighted, RefreshScope, SyntaxTarget};
use crate::app::{View, diff::DiffTarget, update::Reducer};
use crate::report::error_summary;
use crate::repository::{Completion, DiffOrigin};

impl Reducer<'_> {
    /// Routes a repository reply to the feature that sent its request and reports whether
    /// handling the reply needs a redraw.
    pub(super) fn complete(&mut self, completion: Completion) -> bool {
        match completion {
            Completion::Status {
                generation,
                head,
                tracking,
                unstaged,
                staged,
                revert,
            } => {
                let applied = self.complete_refresh(generation, unstaged, staged, revert);
                if applied {
                    self.app.status.set_head(head, tracking);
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
            Completion::Tickets(result) => {
                match result {
                    Ok(snapshot) => self.app.tickets.replace(snapshot),
                    Err(error) => self.app.tickets.set_error(error_summary(&error)),
                }
                return self.app.view == View::Tickets;
            }
            Completion::TicketWritten { receipt, result } => {
                return self.complete_ticket_write(receipt, result);
            }
            Completion::BranchComparison { revision, result } => {
                return self.complete_branch_comparison(revision, result);
            }
            Completion::BranchComparisonDiff { revision, result } => {
                return self.complete_branch_comparison_diff(revision, result);
            }
            Completion::CommitSource { revision, result } => {
                return self.complete_commit_source(revision, result);
            }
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
            Completion::Mutation { receipt, result } => {
                return self.complete_mutation(receipt, result);
            }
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
                if self.app.view == View::Status
                    && request.generation == self.app.refresh.generation
                    && let Some(loaded) = self.app.diff.loaded_mut()
                    && matches!(&loaded.target, DiffTarget::Status { request: current, .. } if *current == request) =>
            {
                loaded.syntax = syntax;
            }
            SyntaxTarget::History {
                generation,
                revision,
                id,
                path,
            } if self.app.view == View::History
                && generation == self.app.refresh.generation
                && let Some(loaded) = self.app.diff.loaded_mut()
                && loaded.commit_revision() == Some(revision)
                && loaded.commit() == Some((&id, &path)) =>
            {
                loaded.syntax = syntax;
            }
            SyntaxTarget::FileHistory { revision, id, path } => {
                return self
                    .app
                    .files
                    .apply_history_syntax(revision, &id, &path, syntax);
            }
            SyntaxTarget::Source {
                request,
                path,
                snapshot,
            } => {
                return self
                    .app
                    .files
                    .apply_source_syntax(&request, &path, snapshot, syntax);
            }
            SyntaxTarget::BranchComparison { revision } => {
                return self.apply_branch_comparison_syntax(revision, syntax);
            }
            SyntaxTarget::CommitSource { revision } => {
                return self.apply_commit_source_syntax(revision, syntax);
            }
            SyntaxTarget::Status(_) | SyntaxTarget::History { .. } => return false,
        }
        true
    }

    pub(super) fn complete_external(&mut self, reply: ExternalReply) {
        match reply {
            ExternalReply::Edited {
                target: EditTarget::Note,
                result,
            } => {
                if let Some(editor) = self.app.foreground.note_editor_mut() {
                    match result {
                        Ok(text) => editor.replace_text(text),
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
                    self.app.chrome.notify("commit message is empty");
                }
                Ok(message) if message.trim_end() != previous_message.trim_end() => {
                    self.prepare_reword(id, message);
                }
                Ok(_) => {}
                Err(error) => {
                    self.app.chrome.notify(Notice::report(&error));
                }
            },
            ExternalReply::Edited {
                target: EditTarget::Ticket { id, previous },
                result,
            } => self.complete_ticket_edit(id, &previous, result),
            ExternalReply::WorktreeEdited(result) => {
                if let Err(error) = result {
                    let missing = matches!(
                        error.current_context(),
                        ExternalError::WorktreeUnavailable(_)
                    );
                    self.app.chrome.notify(Notice::report(&error));
                    if missing {
                        return;
                    }
                }
                self.schedule_external_refresh(RefreshScope::Status);
            }
            ExternalReply::ReviewCopied { draft, result } => match result {
                Ok(()) => {
                    self.app.review.mark_exported(draft);
                    self.app.chrome.notify("Comments copied");
                }
                Err(error) => self.app.chrome.notify(Notice::report(&error)),
            },
        }
    }
}
