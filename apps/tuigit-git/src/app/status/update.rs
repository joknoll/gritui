use crate::app::{
    App, Command, ConfirmAction, Confirmation, DiffKey, DiffLineType, DiffRow, Focus,
    MoveSelection, Mutation, StatusItem,
};
use crate::repository::{BulkScope, UnstageScope};

impl App {
    pub(in crate::app) fn request_selected_diff(&mut self) {
        let Some(key) = self.selected_key() else {
            self.history.diff = None;
            self.diff = None;
            self.diff_key = None;
            return;
        };
        // Refresh the same file in place; never label an old file's content as a new selection.
        if self.history.diff.take().is_some() || self.diff_key.as_ref() != Some(&key) {
            self.diff = None;
            self.diff_key = Some(key.clone());
            self.syntax.clear();
            self.emphasis.clear();
            self.diff_selected = 0;
            self.diff_horizontal = 0;
            self.visual_anchor = None;
            self.active_note = None;
        }
        if self
            .queue_repository(Command::Diff {
                generation: self.generation,
                key,
            })
            .is_err()
        {
            self.diff = None;
            self.diff_key = None;
            self.message = Some("repository operation queue is full".into());
        }
    }

    pub(in crate::app) fn selected_key(&self) -> Option<DiffKey> {
        let staged = match self.status.focus {
            Focus::Unstaged => false,
            Focus::Staged => true,
            Focus::Diff => self.diff_staged,
        };
        let tree = if staged {
            &self.status.staged_tree
        } else {
            &self.status.unstaged_tree
        };
        Some(DiffKey {
            path: tree.selected_file()?.full_path_str().to_owned(),
            staged,
        })
    }

    pub(in crate::app) fn enter_diff(&mut self, staged: bool) -> bool {
        if self.selected_status(staged).is_none() {
            return false;
        }
        self.diff_staged = staged;
        self.status.focus = Focus::Diff;
        if self.selected_key().as_ref() != self.diff_key.as_ref() {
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

    fn selected_status(&self, staged: bool) -> Option<&StatusItem> {
        let tree = if staged {
            &self.status.staged_tree
        } else {
            &self.status.unstaged_tree
        };
        let path = tree.selected_file()?.full_path_str();
        let items = if staged {
            &self.status.staged
        } else {
            &self.status.unstaged
        };
        items.iter().find(|item| item.path == path)
    }

    pub(in crate::app) fn move_selection(&mut self, amount: isize) -> bool {
        let direction = match amount {
            ..=-2 => MoveSelection::PageUp,
            -1 => MoveSelection::Up,
            0 => return false,
            1 => MoveSelection::Down,
            2.. => MoveSelection::PageDown,
        };
        let changed = match self.status.focus {
            Focus::Unstaged => self.status.unstaged_tree.move_selection(direction),
            Focus::Staged => self.status.staged_tree.move_selection(direction),
            Focus::Diff => {
                let old = self.diff_selected;
                self.diff_selected = self
                    .diff_selected
                    .saturating_add_signed(amount)
                    .min(self.diff_len().saturating_sub(1));
                old != self.diff_selected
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
            Focus::Diff => self.diff_selected = 0,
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
            Focus::Diff => self.diff_selected = self.diff_len().saturating_sub(1),
        }
        if self.status.focus != Focus::Diff {
            self.request_selected_diff();
        }
        true
    }

    pub(in crate::app) fn stage_selected(&mut self) -> bool {
        if self.busy {
            return false;
        }
        let mutation = match self.status.focus {
            Focus::Unstaged => self.selected_status(false).map_or_else(
                || {
                    self.status
                        .unstaged_tree
                        .selected_item()
                        .filter(|item| item.kind().is_path())
                        .map(|item| {
                            Mutation::StageBulk(BulkScope::Directory(
                                item.info().full_path_str().to_owned(),
                            ))
                        })
                },
                |item| {
                    Some(Mutation::StageFile {
                        path: item.path.clone(),
                        status: item.status,
                    })
                },
            ),
            Focus::Staged => self.selected_status(true).map_or_else(
                || {
                    self.status
                        .staged_tree
                        .selected_item()
                        .filter(|item| item.kind().is_path())
                        .map(|item| {
                            Mutation::UnstageBulk(UnstageScope::Directory {
                                stored_prefix: item.info().full_path_str().to_owned(),
                            })
                        })
                },
                |item| {
                    Some(Mutation::UnstageFile {
                        path: item.path.clone(),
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
        if self.busy {
            return false;
        }
        let mutation = match self.status.focus {
            Focus::Unstaged if !self.status.unstaged.is_empty() => {
                Some(Mutation::StageBulk(BulkScope::All))
            }
            Focus::Staged if !self.status.staged.is_empty() => {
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
        if self.busy {
            return false;
        }
        let mutation = match self.status.focus {
            Focus::Unstaged => self
                .selected_status(false)
                .map(|item| Mutation::RevertFile {
                    path: item.path.clone(),
                    #[cfg(feature = "grit-read")]
                    opening_generation: self.generation,
                }),
            Focus::Staged => None,
            Focus::Diff => {
                let mutation = self.diff_mutation(true);
                #[cfg(feature = "grit-read")]
                if mutation.is_none()
                    && self
                        .diff_key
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
                    self.message = Some("Cannot safely discard part of this diff".into());
                    return true;
                }
                mutation
            }
        };
        let Some(mutation) = mutation else {
            return false;
        };
        self.confirmation = Some(Confirmation {
            title: "Discard change",
            prompt: "Discard the selected working-tree change?".into(),
            action: ConfirmAction::Mutation(mutation),
        });
        true
    }

    fn diff_mutation(&self, revert: bool) -> Option<Mutation> {
        let key = self.diff_key.clone()?;
        if (revert && key.staged) || self.selected_key().as_ref() != Some(&key) {
            return None;
        }
        #[cfg(feature = "grit-read")]
        let snapshot = crate::repository::status_diff_snapshot(self.diff.as_ref()?);
        #[cfg(feature = "grit-read")]
        let stage_snapshot = self
            .stage_snapshot
            .filter(|(generation, _)| *generation == self.generation)
            .map(|(_, snapshot)| snapshot);
        #[cfg(feature = "grit-read")]
        let approval = || {
            self.discard_approval
                .as_ref()
                .filter(|approval| approval.generation == self.generation)
                .cloned()
        };
        match self.selected_diff_row()? {
            DiffRow::Header(hash) => Some(if revert {
                Mutation::RevertHunk {
                    key,
                    hash,
                    #[cfg(feature = "grit-read")]
                    approval: approval()?,
                }
            } else if key.staged {
                Mutation::UnstageHunk {
                    key,
                    hash,
                    #[cfg(feature = "grit-read")]
                    snapshot,
                }
            } else {
                Mutation::StageHunk {
                    key,
                    hash,
                    #[cfg(feature = "grit-read")]
                    snapshot: stage_snapshot,
                }
            }),
            DiffRow::Line(line, DiffLineType::Add | DiffLineType::Delete) => Some(if revert {
                Mutation::RevertLine {
                    key,
                    line,
                    #[cfg(feature = "grit-read")]
                    approval: approval()?,
                }
            } else if key.staged {
                Mutation::UnstageLine {
                    key,
                    line,
                    #[cfg(feature = "grit-read")]
                    snapshot,
                }
            } else {
                Mutation::StageLine {
                    key,
                    line,
                    #[cfg(feature = "grit-read")]
                    snapshot: stage_snapshot,
                }
            }),
            DiffRow::Line(_, DiffLineType::None | DiffLineType::Header) => None,
        }
    }

    pub(in crate::app) fn selected_diff_row(&self) -> Option<DiffRow> {
        let diff = self.diff.as_ref()?;
        let mut index = 0;
        for hunk in &diff.hunks {
            for line in &hunk.lines {
                if index == self.diff_selected {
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
