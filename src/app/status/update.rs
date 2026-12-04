use crate::app::{
    App, Effect, SyntaxTarget, View,
    diff::{self, DiffRow},
    keymap::{self, Nav, ReviewKey, StatusKey},
    operations::{ConfirmAction, Confirmation},
    review::line_anchor,
    status::Focus,
};
use crate::config::clamp_status_pane;
use crate::paths::{MoveSelection, stored_path_label};
use crate::report::error_summary;
use crate::repository::{
    Command, DiffKey, DiffLineType, DiscardApproval, EditAction, FileEdit, Mutation,
    PartialSelection, PathScope, RemoteOperation, RepositoryResult, RevertCommand, RevertStatus,
    StatusDiff, StatusItemType, UNMANAGED_REVERT, status_diff_snapshot,
};
use crossterm::event::KeyEvent;
use grit_lib::repo_relpath::storage_string;

/// Rows moved by PageUp/PageDown in the Status lists and diff.
const PAGE_ROWS: isize = 10;
/// Columns the diff scrolls sideways per `h`/`l`.
const DIFF_SCROLL_COLUMNS: u16 = 4;
/// Percentage points `<`/`>` move the Status pane divider.
const PANE_STEP: u16 = 2;

impl App {
    pub(in crate::app) fn handle_status_key(&mut self, key: KeyEvent) -> bool {
        let action = keymap::status(key);
        let handled = action.is_some_and(|action| self.apply_status_key(action));
        if !matches!(action, Some(StatusKey::Move(Nav::GPrefix))) {
            self.chrome.pending_g = false;
        }
        handled
    }

    fn apply_status_key(&mut self, action: StatusKey) -> bool {
        let diff_focus = self.status.focus == Focus::Diff;
        match action {
            StatusKey::SwitchList => {
                self.status.focus = match self.status.focus {
                    Focus::Unstaged => Focus::Staged,
                    Focus::Staged | Focus::Diff => Focus::Unstaged,
                };
                self.request_selected_diff();
                true
            }
            StatusKey::Move(Nav::Left) if !diff_focus => self.move_tree_left(),
            StatusKey::Move(Nav::Right) if !diff_focus => {
                self.move_tree_right() || self.enter_diff(self.status.focus == Focus::Staged)
            }
            StatusKey::Move(Nav::Left) => {
                let old = self.diff.horizontal;
                self.diff.horizontal = self.diff.horizontal.saturating_sub(DIFF_SCROLL_COLUMNS);
                old != self.diff.horizontal
            }
            StatusKey::Move(Nav::Right) if !self.diff.fullscreen => {
                self.diff.fullscreen = true;
                true
            }
            StatusKey::Move(Nav::Right) => {
                let old = self.diff.horizontal;
                self.diff.horizontal = self
                    .diff
                    .horizontal
                    .saturating_add(DIFF_SCROLL_COLUMNS)
                    .min(u16::try_from(self.diff.max_width).unwrap_or(u16::MAX));
                old != self.diff.horizontal
            }
            StatusKey::NextPane => match self.status.focus {
                Focus::Staged => self.enter_diff(true),
                Focus::Unstaged => self.focus_list(Focus::Staged),
                Focus::Diff => self.focus_list(Focus::Unstaged),
            },
            StatusKey::PreviousPane => match self.status.focus {
                Focus::Unstaged => self.enter_diff(false),
                Focus::Staged => self.focus_list(Focus::Unstaged),
                Focus::Diff => self.focus_list(Focus::Staged),
            },
            StatusKey::Move(Nav::Down) => self.move_selection(1),
            StatusKey::Move(Nav::Up) => self.move_selection(-1),
            StatusKey::Move(Nav::PageDown) => self.move_selection(PAGE_ROWS),
            StatusKey::Move(Nav::PageUp) => self.move_selection(-PAGE_ROWS),
            StatusKey::Move(Nav::Bottom) => self.move_to_end(),
            StatusKey::Move(Nav::GPrefix) => {
                if self.chrome.pending_g {
                    self.move_to_start();
                    self.chrome.pending_g = false;
                } else {
                    self.chrome.pending_g = true;
                }
                true
            }
            StatusKey::Review(ReviewKey::ToggleVisual) if !diff_focus => false,
            StatusKey::Review(review) => self.apply_review_key(review),
            StatusKey::Stage => self.stage_selected(),
            StatusKey::Discard => self.confirm_discard(),
            StatusKey::Commit
                if self.operations.revert != RevertStatus::None
                    || self.status.focus == Focus::Staged =>
            {
                self.prepare_commit(false)
            }
            StatusKey::AbortRevert => match self.operations.revert {
                RevertStatus::Owned(operation) => {
                    self.request_revert(RevertCommand::PreviewAbort { operation })
                }
                RevertStatus::Unmanaged => {
                    self.chrome.message = Some(UNMANAGED_REVERT.into());
                    true
                }
                RevertStatus::None => false,
            },
            StatusKey::StageAll => self.stage_all(),
            StatusKey::Fetch => self.start_operation(RemoteOperation::Fetch),
            StatusKey::Push => self.start_operation(RemoteOperation::Push),
            StatusKey::OpenFile => self.open_selected_file(),
            StatusKey::ScrollOutput(direction) => self.scroll_output(direction),
            StatusKey::Back if diff_focus => {
                self.diff.fullscreen = false;
                self.status.focus = if self.diff.staged {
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
                self.settings.status_pane_percent =
                    clamp_status_pane(self.settings.status_pane_percent.saturating_sub(PANE_STEP));
                true
            }
            StatusKey::GrowPane => {
                self.settings.status_pane_percent =
                    clamp_status_pane(self.settings.status_pane_percent.saturating_add(PANE_STEP));
                true
            }
        }
    }

    fn focus_list(&mut self, focus: Focus) -> bool {
        self.status.focus = focus;
        self.request_selected_diff();
        true
    }

    pub(in crate::app) fn request_selected_diff(&mut self) {
        let Some(key) = self.selected_key() else {
            self.history.diff = None;
            self.diff.file = None;
            self.diff.key = None;
            return;
        };
        // Refresh the same file in place; never label an old file's content as a new selection.
        if self.history.diff.take().is_some() || self.diff.key.as_ref() != Some(&key) {
            self.diff.open(Some(key.clone()));
            self.notes.active = None;
        }
        if self
            .queue_repository(Command::Diff {
                generation: self.refresh.generation,
                key,
            })
            .is_err()
        {
            self.diff.file = None;
            self.diff.key = None;
        }
    }

    /// Applies a reply to `request_selected_diff` if it still answers the shown selection.
    pub(in crate::app) fn complete_status_diff(
        &mut self,
        generation: u64,
        key: DiffKey,
        result: RepositoryResult<StatusDiff>,
    ) -> bool {
        if self.view != View::Status
            || generation != self.refresh.generation
            || self.selected_key().as_ref() != Some(&key)
        {
            return false;
        }
        match result {
            Ok(status_diff) => self.install_status_diff(generation, key, status_diff),
            Err(error) => {
                self.review.mark_content_unavailable(&key.path);
                self.diff.file = None;
                self.diff.discard_approval = None;
                self.diff.syntax.clear();
                self.chrome.message = Some(error_summary(&error));
            }
        }
        true
    }

    fn install_status_diff(
        &mut self,
        generation: u64,
        key: DiffKey,
        StatusDiff {
            diff,
            stage_snapshot,
            discard_snapshot,
        }: StatusDiff,
    ) {
        self.history.diff = None;
        self.diff.discard_approval = discard_snapshot.map(|snapshot| DiscardApproval {
            generation,
            snapshot,
        });
        self.diff.emphasis = diff::prepare_emphasis(&diff);
        self.diff.max_width = diff::max_line_width(&diff);
        let target = SyntaxTarget::Status {
            generation,
            key: key.clone(),
        };
        let job = diff::syntax_job(target, &stored_path_label(&key.path), &diff);
        self.context.effects.push(Effect::Highlight(job));
        let anchors = diff
            .diff_lines()
            .filter_map(|line| {
                let (side, number) = line_anchor(line);
                number.map(|number| (side, number, line.content.to_string()))
            })
            .collect::<Vec<_>>();
        self.diff.file = Some(diff);
        self.diff.stage_snapshot = stage_snapshot.map(|snapshot| (generation, snapshot));
        self.diff.syntax.clear();
        self.diff.selected = 0;
        self.diff.horizontal = 0;
        self.diff.visual_anchor = None;
        if anchors.is_empty() {
            self.review.mark_content_unavailable(&key.path);
        } else {
            self.review.reconcile(&key.path, generation, &anchors);
        }
        self.diff.key = Some(key);
    }

    pub(in crate::app) fn selected_key(&self) -> Option<DiffKey> {
        let staged = match self.status.focus {
            Focus::Unstaged => false,
            Focus::Staged => true,
            Focus::Diff => self.diff.staged,
        };
        let tree = if staged {
            &self.status.staged_tree
        } else {
            &self.status.unstaged_tree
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
        self.diff.staged = staged;
        self.status.focus = Focus::Diff;
        if self.selected_key().as_ref() != self.diff.key.as_ref() {
            self.request_selected_diff();
        }
        true
    }

    pub(in crate::app) fn move_tree_left(&mut self) -> bool {
        self.move_tree(MoveSelection::Left)
    }

    /// Opens a directory or steps into it; on a file the caller opens the diff instead.
    pub(in crate::app) fn move_tree_right(&mut self) -> bool {
        let staged = self.status.focus == Focus::Staged;
        if self.status.focus == Focus::Diff || self.selected_status(staged).is_some() {
            return false;
        }
        self.move_tree(MoveSelection::Right)
    }

    /// Moves within the focused tree; the preview follows only when the selected file changes,
    /// so collapsing or expanding a directory keeps it.
    fn move_tree(&mut self, movement: MoveSelection) -> bool {
        let before = self.selected_key();
        let changed = match self.status.focus {
            Focus::Unstaged => self.status.unstaged_tree.move_selection(movement),
            Focus::Staged => self.status.staged_tree.move_selection(movement),
            Focus::Diff => return false,
        };
        if changed && self.selected_key() != before {
            self.request_selected_diff();
        }
        changed
    }

    fn selected_status(&self, staged: bool) -> Option<(&[u8], StatusItemType)> {
        let tree = if staged {
            &self.status.staged_tree
        } else {
            &self.status.unstaged_tree
        };
        tree.selected_file().map(|(path, &status)| (path, status))
    }

    pub(in crate::app) fn move_selection(&mut self, amount: isize) -> bool {
        let height = match self.status.focus {
            Focus::Unstaged => self.context.metrics.unstaged_height,
            Focus::Staged => self.context.metrics.staged_height,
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
        let changed = match self.status.focus {
            Focus::Unstaged => self.status.unstaged_tree.move_selection(direction),
            Focus::Staged => self.status.staged_tree.move_selection(direction),
            Focus::Diff => self.move_diff_selection(amount),
        };
        if changed && self.status.focus != Focus::Diff {
            self.request_selected_diff();
        }
        changed
    }

    pub(in crate::app) fn move_to_start(&mut self) {
        match self.status.focus {
            Focus::Unstaged => {
                self.status.unstaged_tree.move_selection(MoveSelection::Top);
            }
            Focus::Staged => {
                self.status.staged_tree.move_selection(MoveSelection::Top);
            }
            Focus::Diff => self.diff.selected = 0,
        }
        if self.status.focus != Focus::Diff {
            self.request_selected_diff();
        }
    }

    pub(in crate::app) fn move_to_end(&mut self) -> bool {
        match self.status.focus {
            Focus::Unstaged => {
                self.status.unstaged_tree.move_selection(MoveSelection::End);
            }
            Focus::Staged => {
                self.status.staged_tree.move_selection(MoveSelection::End);
            }
            Focus::Diff => self.diff.selected = self.diff_len().saturating_sub(1),
        }
        if self.status.focus != Focus::Diff {
            self.request_selected_diff();
        }
        true
    }

    pub(in crate::app) fn stage_selected(&mut self) -> bool {
        if self.status_edits_wait() {
            return false;
        }
        let mutation = match self.status.focus {
            Focus::Unstaged => self.selected_status(false).map_or_else(
                || {
                    self.status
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
                    self.status.staged_tree.selected_directory().map(|path| {
                        Mutation::UnstageBulk(PathScope::Directory(storage_string(path)))
                    })
                },
                |(path, _)| Some(file_edit(path, EditAction::Unstage)),
            ),
            Focus::Diff => self.diff_edit(false),
        };
        if let Some(mutation) = mutation {
            self.send_mutation(mutation);
            true
        } else {
            false
        }
    }

    pub(in crate::app) fn stage_all(&mut self) -> bool {
        if self.status_edits_wait() {
            return false;
        }
        let mutation = match self.status.focus {
            Focus::Unstaged if self.status.unstaged_tree.file_count() != 0 => {
                Some(Mutation::StageBulk(PathScope::All))
            }
            Focus::Staged if self.status.staged_tree.file_count() != 0 => {
                Some(Mutation::UnstageBulk(PathScope::All))
            }
            _ => None,
        };
        if let Some(mutation) = mutation {
            self.send_mutation(mutation);
            true
        } else {
            false
        }
    }

    /// Asks before discarding the selected working-tree change; this never reverts a commit.
    pub(in crate::app) fn confirm_discard(&mut self) -> bool {
        if self.status_edits_wait() {
            return false;
        }
        let mutation = match self.status.focus {
            Focus::Unstaged => self.selected_status(false).map(|(path, _)| {
                file_edit(
                    path,
                    EditAction::Discard {
                        opening_generation: self.refresh.generation,
                    },
                )
            }),
            Focus::Staged => None,
            Focus::Diff => {
                let mutation = self.diff_edit(true);
                if mutation.is_none()
                    && self
                        .diff
                        .key
                        .as_ref()
                        .is_some_and(|key| !key.staged && self.selected_key().as_ref() == Some(key))
                    && matches!(
                        self.selected_diff_row(),
                        Some(
                            DiffRow::Header(_)
                                | DiffRow::Line(_, DiffLineType::Add | DiffLineType::Delete)
                        )
                    )
                {
                    self.chrome.message = Some("Cannot safely discard part of this diff".into());
                    return true;
                }
                mutation
            }
        };
        let Some(mutation) = mutation else {
            return false;
        };
        self.operations.confirmation = Some(Confirmation {
            title: "Discard change",
            prompt: "Discard the selected working-tree change?".into(),
            action: ConfirmAction::Mutation(mutation),
        });
        true
    }

    /// Status edits act on the shown snapshot, so they wait for its refresh and for earlier
    /// edits; a running commit, fetch or push is reported when the edit is sent.
    fn status_edits_wait(&self) -> bool {
        self.refresh.status_in_flight
            || self.operations.queued_writes > 0
            || self.operations.revert_request
    }

    /// The exact edit of the hunk or line under the diff cursor; the shown side decides
    /// between staging and unstaging, and only the worktree side can be discarded.
    fn diff_edit(&self, discard: bool) -> Option<Mutation> {
        let key = self.diff.key.as_ref()?;
        if (discard && key.staged) || self.selected_key().as_ref() != Some(key) {
            return None;
        }
        let selection = match self.selected_diff_row()? {
            DiffRow::Header(hash) => PartialSelection::Hunk(hash),
            DiffRow::Line(line, DiffLineType::Add | DiffLineType::Delete) => {
                PartialSelection::Line(line)
            }
            DiffRow::Line(_, DiffLineType::None | DiffLineType::Header) => return None,
        };
        let current = |generation: u64| generation == self.refresh.generation;
        let action = if discard {
            EditAction::DiscardPart {
                selection,
                approval: self
                    .diff
                    .discard_approval
                    .as_ref()
                    .filter(|approval| current(approval.generation))
                    .cloned()?,
            }
        } else if key.staged {
            EditAction::UnstagePart {
                selection,
                snapshot: status_diff_snapshot(self.diff.file.as_ref()?),
            }
        } else {
            EditAction::StagePart {
                selection,
                snapshot: self
                    .diff
                    .stage_snapshot
                    .filter(|(generation, _)| current(*generation))
                    .map(|(_, snapshot)| snapshot),
            }
        };
        Some(Mutation::Edit(FileEdit {
            path: key.path.clone(),
            action,
        }))
    }

    pub(in crate::app) fn selected_diff_row(&self) -> Option<DiffRow> {
        let diff = self.diff.file.as_ref()?;
        let mut index = 0;
        for hunk in &diff.hunks {
            for line in &hunk.lines {
                if index == self.diff.selected {
                    return Some(if line.line_type == DiffLineType::Header {
                        DiffRow::Header(hunk.header_hash)
                    } else {
                        DiffRow::Line(line.position, line.line_type)
                    });
                }
                index += 1;
            }
        }
        None
    }
}

fn file_edit(path: &[u8], action: EditAction) -> Mutation {
    Mutation::Edit(FileEdit {
        path: storage_string(path),
        action,
    })
}
