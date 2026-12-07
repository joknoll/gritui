use crate::app::{
    Effect, SyntaxTarget, View,
    diff::{self, DiffPreview, DiffRow, DiffTarget},
    keymap::{self, Nav, StatusKey},
    operations::{ConfirmAction, Confirmation},
    review::line_anchor,
    status::Focus,
    update::Reducer,
};
use crate::config::clamp_status_pane;
use crate::paths::MoveSelection;
use crate::report::error_summary;
use crate::repository::path::storage_string;
use crate::repository::{
    Command, DiffKey, DiffLineType, DiscardApproval, EditAction, FileEdit, Mutation,
    PartialSelection, PathScope, RemoteOperation, RepositoryResult, RevertStatus, StatusDiff,
    StatusDiffRequest, StatusItemType, status_diff_snapshot,
};
use crossterm::event::KeyEvent;

/// Rows moved by PageUp/PageDown in the Status lists and diff.
const PAGE_ROWS: isize = 10;
/// Columns the diff scrolls sideways per `h`/`l`.
const DIFF_SCROLL_COLUMNS: u16 = 4;
/// Percentage points `<`/`>` move the Status pane divider.
const PANE_STEP: u16 = 2;

#[derive(Clone, Copy)]
enum PartialEditIntent {
    StageOrUnstage,
    Discard,
}

enum PartialEdit {
    NotApplicable,
    MissingDiscardApproval,
    Ready(FileEdit),
}

impl Reducer<'_> {
    pub(in crate::app) fn handle_status_key(&mut self, key: KeyEvent) -> bool {
        let action = keymap::status(key);
        let handled = action.is_some_and(|action| self.apply_status_key(action));
        if !matches!(action, Some(StatusKey::Move(Nav::GPrefix))) {
            self.app.chrome.pending_g = false;
        }
        handled
    }

    fn apply_status_key(&mut self, action: StatusKey) -> bool {
        let diff_focus = self.app.status.focus == Focus::Diff;
        match action {
            StatusKey::SwitchList => {
                self.app.status.focus = match self.app.status.focus {
                    Focus::Unstaged => Focus::Staged,
                    Focus::Staged | Focus::Diff => Focus::Unstaged,
                };
                self.request_selected_diff();
                true
            }
            StatusKey::Move(Nav::Left) if !diff_focus => self.move_tree(MoveSelection::Left),
            StatusKey::Move(Nav::Right) if !diff_focus => {
                self.move_tree_right() || self.enter_diff(self.app.status.focus == Focus::Staged)
            }
            StatusKey::Move(Nav::Left) => {
                let old = self.app.diff.horizontal;
                self.app.diff.horizontal =
                    self.app.diff.horizontal.saturating_sub(DIFF_SCROLL_COLUMNS);
                old != self.app.diff.horizontal
            }
            StatusKey::Move(Nav::Right) if !self.app.diff.fullscreen => {
                self.app.diff.fullscreen = true;
                true
            }
            StatusKey::Move(Nav::Right) => {
                let old = self.app.diff.horizontal;
                self.app.diff.horizontal = self
                    .app
                    .diff
                    .horizontal
                    .saturating_add(DIFF_SCROLL_COLUMNS)
                    .min(
                        u16::try_from(self.app.diff.loaded().map_or(0, |diff| diff.max_width))
                            .unwrap_or(u16::MAX),
                    );
                old != self.app.diff.horizontal
            }
            StatusKey::NextPane => match self.app.status.focus {
                Focus::Staged => self.enter_diff(true),
                Focus::Unstaged => self.focus_list(Focus::Staged),
                Focus::Diff => self.focus_list(Focus::Unstaged),
            },
            StatusKey::PreviousPane => match self.app.status.focus {
                Focus::Unstaged => self.enter_diff(false),
                Focus::Staged => self.focus_list(Focus::Unstaged),
                Focus::Diff => self.focus_list(Focus::Staged),
            },
            StatusKey::Move(Nav::Down) => self.move_selection(1),
            StatusKey::Move(Nav::Up) => self.move_selection(-1),
            StatusKey::Move(Nav::PageDown) => self.move_selection(PAGE_ROWS),
            StatusKey::Move(Nav::PageUp) => self.move_selection(-PAGE_ROWS),
            StatusKey::Move(Nav::Bottom) => self.move_to_edge(true),
            StatusKey::Move(Nav::GPrefix) => {
                if self.app.chrome.pending_g {
                    self.move_to_edge(false);
                    self.app.chrome.pending_g = false;
                } else {
                    self.app.chrome.pending_g = true;
                }
                true
            }
            StatusKey::Review(review) => self.apply_review_key(review),
            StatusKey::Stage => self.stage_selected(),
            StatusKey::Discard => self.confirm_discard(),
            StatusKey::Commit
                if self.app.operations.revert != RevertStatus::None
                    || self.app.status.focus == Focus::Staged =>
            {
                self.prepare_commit(false)
            }
            StatusKey::StageAll => self.stage_all(),
            StatusKey::Fetch => self.start_operation(RemoteOperation::Fetch),
            StatusKey::Push => self.start_operation(RemoteOperation::Push),
            StatusKey::OpenFile => self.open_selected_file(),
            StatusKey::Back if diff_focus => {
                self.app.diff.fullscreen = false;
                self.app.status.focus = if self.app.diff.staged {
                    Focus::Staged
                } else {
                    Focus::Unstaged
                };
                true
            }
            StatusKey::Move(Nav::Top) | StatusKey::Commit | StatusKey::Back => false,
            StatusKey::Reload => {
                self.reload();
                true
            }
            StatusKey::ShrinkPane => {
                self.app.settings.status_pane_percent = clamp_status_pane(
                    self.app
                        .settings
                        .status_pane_percent
                        .saturating_sub(PANE_STEP),
                );
                true
            }
            StatusKey::GrowPane => {
                self.app.settings.status_pane_percent = clamp_status_pane(
                    self.app
                        .settings
                        .status_pane_percent
                        .saturating_add(PANE_STEP),
                );
                true
            }
        }
    }

    fn focus_list(&mut self, focus: Focus) -> bool {
        self.app.status.focus = focus;
        self.request_selected_diff();
        true
    }

    pub(in crate::app) fn request_selected_diff(&mut self) {
        let Some(key) = self.selected_key() else {
            self.app.diff.open(DiffPreview::Empty);
            return;
        };
        let request = StatusDiffRequest {
            generation: self.app.refresh.generation,
            revision: self.app.diff.status_revision.wrapping_add(1),
            key,
        };
        if self
            .queue_repository(Command::Diff(request.clone()))
            .is_err()
        {
            // Keep an accepted request for the same selection eligible to complete.
            if !self
                .app
                .diff
                .pending_status()
                .is_some_and(|pending| pending.key == request.key)
            {
                self.app.diff.open(DiffPreview::Empty);
            }
            return;
        }
        if self.app.diff.status_key() != Some(&request.key) {
            self.app.notes.active = None;
        }
        self.app.diff.begin_status_request(request);
    }

    /// Applies a reply only to the accepted request it answers, even after reselecting a file.
    pub(in crate::app) fn complete_status_diff(
        &mut self,
        request: StatusDiffRequest,
        result: RepositoryResult<Box<StatusDiff>>,
    ) -> bool {
        if self.app.diff.pending_status() != Some(&request) {
            return false;
        }
        if self.app.view != View::Status
            || request.generation != self.app.refresh.generation
            || self.selected_key().as_ref() != Some(&request.key)
        {
            self.app.diff.retire_status_request();
            return false;
        }
        match result {
            Ok(status_diff) => self.install_status_diff(request, *status_diff),
            Err(error) => {
                self.app.review.mark_content_unavailable(&request.key.path);
                self.app
                    .diff
                    .open(DiffPreview::UnavailableStatus(request.key));
                self.app.chrome.message = Some(error_summary(&error));
            }
        }
        true
    }

    fn install_status_diff(
        &mut self,
        request: StatusDiffRequest,
        StatusDiff {
            diff,
            stage_snapshot,
            discard_snapshot,
        }: StatusDiff,
    ) {
        let path = &request.key.path;
        let target = SyntaxTarget::Status(request.clone());
        let job = diff::syntax_job(target, path, &diff);
        self.effects.push(Effect::Highlight(job));
        let anchors = diff
            .diff_lines()
            .filter_map(|line| {
                let (side, number) = line_anchor(line);
                number.map(|number| (side, number, line.content.to_string()))
            })
            .collect::<Vec<_>>();
        if anchors.is_empty() {
            self.app.review.mark_content_unavailable(path);
        } else {
            self.app.review.reconcile(path, &anchors);
        }
        let discard_approval = discard_snapshot.map(|snapshot| DiscardApproval {
            generation: request.generation,
            snapshot,
        });
        let target = DiffTarget::Status {
            request,
            stage_snapshot,
            discard_approval,
        };
        self.app.diff.open(DiffPreview::loaded(target, diff));
    }

    pub(in crate::app) fn selected_key(&self) -> Option<DiffKey> {
        let staged = match self.app.status.focus {
            Focus::Unstaged => false,
            Focus::Staged => true,
            Focus::Diff => self.app.diff.staged,
        };
        let tree = if staged {
            &self.app.status.staged_tree
        } else {
            &self.app.status.unstaged_tree
        };
        Some(DiffKey {
            path: storage_string(tree.selected_file()?.0),
            staged,
        })
    }

    pub(in crate::app) fn enter_diff(&mut self, staged: bool) -> bool {
        if self.selected_status(staged).is_none() {
            return false;
        }
        self.app.diff.staged = staged;
        self.app.status.focus = Focus::Diff;
        if self.selected_key().as_ref() != self.app.diff.status_key()
            || matches!(self.app.diff.preview, DiffPreview::UnavailableStatus(_))
        {
            self.request_selected_diff();
        }
        true
    }

    /// Opens a directory or steps into it; on a file the caller opens the diff instead.
    pub(in crate::app) fn move_tree_right(&mut self) -> bool {
        let staged = self.app.status.focus == Focus::Staged;
        if self.app.status.focus == Focus::Diff || self.selected_status(staged).is_some() {
            return false;
        }
        self.move_tree(MoveSelection::Right)
    }

    /// Moves within the focused tree; the preview follows only when the selected file changes,
    /// so collapsing or expanding a directory keeps it.
    fn move_tree(&mut self, movement: MoveSelection) -> bool {
        let before = self.selected_key();
        let changed = match self.app.status.focus {
            Focus::Unstaged => self.app.status.unstaged_tree.move_selection(movement),
            Focus::Staged => self.app.status.staged_tree.move_selection(movement),
            Focus::Diff => return false,
        };
        if changed && self.selected_key() != before {
            self.request_selected_diff();
        }
        changed
    }

    fn selected_status(&self, staged: bool) -> Option<(&[u8], StatusItemType)> {
        let tree = if staged {
            &self.app.status.staged_tree
        } else {
            &self.app.status.unstaged_tree
        };
        tree.selected_file().map(|(path, &status)| (path, status))
    }

    pub(in crate::app) fn move_selection(&mut self, amount: isize) -> bool {
        let height = match self.app.status.focus {
            Focus::Unstaged => self.metrics.unstaged_height,
            Focus::Staged => self.metrics.staged_height,
            Focus::Diff => None,
        }
        .unwrap_or_default();
        let direction = match amount {
            ..=-2 => MoveSelection::PageUp(height),
            -1 => MoveSelection::Up,
            0 => return false,
            1 => MoveSelection::Down,
            2.. => MoveSelection::PageDown(height),
        };
        let changed = match self.app.status.focus {
            Focus::Unstaged => self.app.status.unstaged_tree.move_selection(direction),
            Focus::Staged => self.app.status.staged_tree.move_selection(direction),
            Focus::Diff => self.move_diff_selection(amount),
        };
        if changed && self.app.status.focus != Focus::Diff {
            self.request_selected_diff();
        }
        changed
    }

    /// Moves the focused list or diff to its first or last row.
    fn move_to_edge(&mut self, end: bool) -> bool {
        let movement = if end {
            MoveSelection::End
        } else {
            MoveSelection::Top
        };
        match self.app.status.focus {
            Focus::Unstaged => self.app.status.unstaged_tree.move_selection(movement),
            Focus::Staged => self.app.status.staged_tree.move_selection(movement),
            Focus::Diff => {
                self.app.diff.selected = if end {
                    self.app.diff_len().saturating_sub(1)
                } else {
                    0
                };
                return true;
            }
        };
        self.request_selected_diff();
        true
    }

    pub(in crate::app) fn stage_selected(&mut self) -> bool {
        if self.status_edits_wait() {
            return false;
        }
        let mutation = match self.app.status.focus {
            Focus::Unstaged => self.selected_status(false).map_or_else(
                || {
                    self.app
                        .status
                        .unstaged_tree
                        .selected_directory()
                        .map(|path| Mutation::StageBulk(PathScope::Directory(storage_string(path))))
                },
                |(path, status)| {
                    let action = if status == StatusItemType::Deleted {
                        EditAction::StageDeletion
                    } else {
                        EditAction::Stage
                    };
                    Some(file_edit(path, action))
                },
            ),
            Focus::Staged => self.selected_status(true).map_or_else(
                || {
                    self.app
                        .status
                        .staged_tree
                        .selected_directory()
                        .map(|path| {
                            Mutation::UnstageBulk(PathScope::Directory(storage_string(path)))
                        })
                },
                |(path, _)| Some(file_edit(path, EditAction::Unstage)),
            ),
            Focus::Diff => match self.partial_edit(PartialEditIntent::StageOrUnstage) {
                PartialEdit::Ready(edit) => Some(Mutation::Edit(edit)),
                PartialEdit::NotApplicable | PartialEdit::MissingDiscardApproval => None,
            },
        };
        let Some(mutation) = mutation else {
            return false;
        };
        self.send_mutation(mutation);
        true
    }

    pub(in crate::app) fn stage_all(&mut self) -> bool {
        if self.status_edits_wait() {
            return false;
        }
        let mutation = match self.app.status.focus {
            Focus::Unstaged if self.app.status.unstaged_tree.file_count() != 0 => {
                Some(Mutation::StageBulk(PathScope::All))
            }
            Focus::Staged if self.app.status.staged_tree.file_count() != 0 => {
                Some(Mutation::UnstageBulk(PathScope::All))
            }
            Focus::Unstaged | Focus::Staged | Focus::Diff => None,
        };
        let Some(mutation) = mutation else {
            return false;
        };
        self.send_mutation(mutation);
        true
    }

    /// Asks before discarding the selected working-tree change; this never reverts a commit.
    pub(in crate::app) fn confirm_discard(&mut self) -> bool {
        if self.status_edits_wait() {
            return false;
        }
        let mutation = match self.app.status.focus {
            Focus::Unstaged => self.selected_status(false).map(|(path, _)| {
                file_edit(
                    path,
                    EditAction::Discard {
                        opening_generation: self.app.refresh.generation,
                    },
                )
            }),
            Focus::Staged => None,
            Focus::Diff => match self.partial_edit(PartialEditIntent::Discard) {
                PartialEdit::Ready(edit) => Some(Mutation::Edit(edit)),
                PartialEdit::NotApplicable => None,
                PartialEdit::MissingDiscardApproval => {
                    self.app.chrome.message =
                        Some("Cannot safely discard part of this diff".into());
                    return true;
                }
            },
        };
        let Some(mutation) = mutation else {
            return false;
        };
        self.app.show_confirmation(Confirmation {
            title: "Discard change",
            prompt: "Discard the selected working-tree change?".into(),
            action: ConfirmAction::Mutation(mutation),
        });
        true
    }

    /// Status edits act on the shown snapshot, so they wait for its refresh and for earlier
    /// edits; a running commit, fetch or push is reported when the edit is sent.
    fn status_edits_wait(&self) -> bool {
        self.app.refresh.status_in_flight
            || self.app.operations.has_queued_writes()
            || self.app.operations.revert_pending()
    }

    /// The exact edit of the hunk or line under the diff cursor; the shown side decides
    /// between staging and unstaging, and only the worktree side can be discarded.
    fn partial_edit(&self, intent: PartialEditIntent) -> PartialEdit {
        let Some(loaded) = self.app.diff.loaded() else {
            return PartialEdit::NotApplicable;
        };
        let DiffTarget::Status {
            request,
            stage_snapshot,
            discard_approval,
        } = &loaded.target
        else {
            return PartialEdit::NotApplicable;
        };
        let key = &request.key;
        if self.selected_key().as_ref() != Some(key) {
            return PartialEdit::NotApplicable;
        }
        let selection = match self.selected_diff_row() {
            Some(DiffRow::Header(hash)) => PartialSelection::Hunk(hash),
            Some(DiffRow::Line(line, DiffLineType::Add | DiffLineType::Delete)) => {
                PartialSelection::Line(line)
            }
            Some(DiffRow::Line(_, DiffLineType::None | DiffLineType::Header)) | None => {
                return PartialEdit::NotApplicable;
            }
        };
        let current = |generation: u64| generation == self.app.refresh.generation;
        let action = match intent {
            PartialEditIntent::Discard if key.staged => return PartialEdit::NotApplicable,
            PartialEditIntent::Discard => {
                let Some(approval) = discard_approval
                    .as_ref()
                    .filter(|approval| current(approval.generation))
                else {
                    return PartialEdit::MissingDiscardApproval;
                };
                EditAction::DiscardPart {
                    selection,
                    approval: approval.clone(),
                }
            }
            PartialEditIntent::StageOrUnstage if key.staged => EditAction::UnstagePart {
                selection,
                snapshot: status_diff_snapshot(&loaded.file),
            },
            PartialEditIntent::StageOrUnstage => EditAction::StagePart {
                selection,
                snapshot: stage_snapshot.filter(|_| current(request.generation)),
            },
        };
        PartialEdit::Ready(FileEdit {
            path: key.path.clone(),
            action,
        })
    }

    pub(in crate::app) fn selected_diff_row(&self) -> Option<DiffRow> {
        let diff = self.app.diff.file()?;
        let (hunk, line) = diff
            .hunks
            .iter()
            .flat_map(|hunk| hunk.lines.iter().map(move |line| (hunk, line)))
            .nth(self.app.diff.selected)?;
        Some(if line.line_type == DiffLineType::Header {
            DiffRow::Header(hunk.header_hash)
        } else {
            DiffRow::Line(line.position, line.line_type)
        })
    }
}

fn file_edit(path: &[u8], action: EditAction) -> Mutation {
    Mutation::Edit(FileEdit {
        path: storage_string(path),
        action,
    })
}
