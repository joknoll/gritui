use crate::app::{
    App,
    diff::DiffRow,
    operations::{ConfirmAction, Confirmation},
    status::Focus,
};
use crate::path_tree::MoveSelection;
use crate::repository::{BulkScope, UnstageScope};
use crate::repository::{Command, DiffKey, DiffLineType, Mutation, StatusItemType};
use grit_lib::repo_relpath::storage_string;

impl App {
    pub(in crate::app) fn request_selected_diff(&mut self) {
        let Some(key) = self.selected_key() else {
            self.history.diff = None;
            self.diff.file = None;
            self.diff.key = None;
            return;
        };
        // Refresh the same file in place; never label an old file's content as a new selection.
        if self.history.diff.take().is_some() || self.diff.key.as_ref() != Some(&key) {
            self.diff.file = None;
            self.diff.key = Some(key.clone());
            self.diff.syntax.clear();
            self.diff.emphasis.clear();
            self.diff.selected = 0;
            self.diff.horizontal = 0;
            self.diff.visual_anchor = None;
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
            self.chrome.message = Some("repository operation queue is full".into());
        }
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
        match self.status.focus {
            Focus::Unstaged => self
                .status
                .unstaged_tree
                .move_selection(MoveSelection::Left),
            Focus::Staged => self.status.staged_tree.move_selection(MoveSelection::Left),
            Focus::Diff => false,
        }
    }

    pub(in crate::app) fn move_tree_right(&mut self) -> bool {
        let tree = match self.status.focus {
            Focus::Unstaged => &mut self.status.unstaged_tree,
            Focus::Staged => &mut self.status.staged_tree,
            Focus::Diff => return false,
        };
        if tree.selected_file().is_some() {
            return false;
        }
        tree.move_selection(MoveSelection::Right)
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
            Focus::Diff => {
                let old = self.diff.selected;
                self.diff.selected = self
                    .diff
                    .selected
                    .saturating_add_signed(amount)
                    .min(self.diff_len().saturating_sub(1));
                old != self.diff.selected
            }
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
        if self.operations.busy {
            return false;
        }
        let mutation = match self.status.focus {
            Focus::Unstaged => self.selected_status(false).map_or_else(
                || {
                    self.status
                        .unstaged_tree
                        .selected_directory()
                        .map(|path| Mutation::StageBulk(BulkScope::Directory(storage_string(path))))
                },
                |(path, status)| {
                    Some(Mutation::StageFile {
                        path: storage_string(path),
                        status,
                    })
                },
            ),
            Focus::Staged => self.selected_status(true).map_or_else(
                || {
                    self.status.staged_tree.selected_directory().map(|path| {
                        Mutation::UnstageBulk(UnstageScope::Directory {
                            stored_prefix: storage_string(path),
                        })
                    })
                },
                |(path, _)| {
                    Some(Mutation::UnstageFile {
                        path: storage_string(path),
                    })
                },
            ),
            Focus::Diff => self.diff_mutation(false),
        };
        if let Some(mutation) = mutation {
            self.send_mutation(mutation);
            true
        } else {
            false
        }
    }

    pub(in crate::app) fn stage_all(&mut self) -> bool {
        if self.operations.busy {
            return false;
        }
        let mutation = match self.status.focus {
            Focus::Unstaged if self.status.unstaged_tree.file_count() != 0 => {
                Some(Mutation::StageBulk(BulkScope::All))
            }
            Focus::Staged if self.status.staged_tree.file_count() != 0 => {
                Some(Mutation::UnstageBulk(UnstageScope::AllStaged))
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

    pub(in crate::app) fn confirm_revert(&mut self) -> bool {
        if self.operations.busy {
            return false;
        }
        let mutation = match self.status.focus {
            Focus::Unstaged => self
                .selected_status(false)
                .map(|(path, _)| Mutation::RevertFile {
                    path: storage_string(path),
                    opening_generation: self.refresh.generation,
                }),
            Focus::Staged => None,
            Focus::Diff => {
                let mutation = self.diff_mutation(true);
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

    fn diff_mutation(&self, revert: bool) -> Option<Mutation> {
        let key = self.diff.key.clone()?;
        if (revert && key.staged) || self.selected_key().as_ref() != Some(&key) {
            return None;
        }
        let snapshot = crate::repository::status_diff_snapshot(self.diff.file.as_ref()?);
        let stage_snapshot = self
            .diff
            .stage_snapshot
            .filter(|(generation, _)| *generation == self.refresh.generation)
            .map(|(_, snapshot)| snapshot);
        let approval = || {
            self.diff
                .discard_approval
                .as_ref()
                .filter(|approval| approval.generation == self.refresh.generation)
                .cloned()
        };
        match self.selected_diff_row()? {
            DiffRow::Header(hash) => Some(if revert {
                Mutation::RevertHunk {
                    key,
                    hash,
                    approval: approval()?,
                }
            } else if key.staged {
                Mutation::UnstageHunk {
                    key,
                    hash,
                    snapshot,
                }
            } else {
                Mutation::StageHunk {
                    key,
                    hash,
                    snapshot: stage_snapshot,
                }
            }),
            DiffRow::Line(line, DiffLineType::Add | DiffLineType::Delete) => Some(if revert {
                Mutation::RevertLine {
                    key,
                    line,
                    approval: approval()?,
                }
            } else if key.staged {
                Mutation::UnstageLine {
                    key,
                    line,
                    snapshot,
                }
            } else {
                Mutation::StageLine {
                    key,
                    line,
                    snapshot: stage_snapshot,
                }
            }),
            DiffRow::Line(_, DiffLineType::None | DiffLineType::Header) => None,
        }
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
