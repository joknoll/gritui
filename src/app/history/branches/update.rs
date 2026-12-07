use crate::app::input::Foreground;
use crate::app::keymap;
use crate::app::keymap::BranchKey;
use crate::app::keymap::Nav;
use crate::app::{
    history::{HistoryInput, HistoryInputKind},
    operations::{ConfirmAction, Confirmation},
    update::Reducer,
};
use crate::report::error_summary;
use crate::repository::{BranchEntry, CheckoutSelection, Command, Mutation, RepositoryResult};
use crossterm::event::KeyEvent;

impl Reducer<'_> {
    pub(in crate::app::history) fn handle_branch_key(&mut self, key: KeyEvent) -> bool {
        let len = self.app.history.branches.entries.len();
        match keymap::branches(key) {
            Some(BranchKey::Close) => self.app.history.branches.open = false,
            Some(BranchKey::Move(Nav::Down)) => {
                self.app.history.branches.selected = self
                    .app
                    .history
                    .branches
                    .selected
                    .saturating_add(1)
                    .min(len.saturating_sub(1));
            }
            Some(BranchKey::Move(Nav::Up)) => {
                self.app.history.branches.selected =
                    self.app.history.branches.selected.saturating_sub(1);
            }
            Some(BranchKey::Search) => {
                self.app.foreground = Foreground::HistoryInput(HistoryInput {
                    title: "Search branches",
                    value: String::new(),
                    kind: HistoryInputKind::BranchSearch,
                });
            }
            Some(BranchKey::NextMatch) => return self.move_branch_match(1),
            Some(BranchKey::PreviousMatch) => return self.move_branch_match(-1),
            Some(BranchKey::Checkout) => return self.checkout_selected_branch(),
            Some(BranchKey::CompareWithHead) => return self.open_branch_review(),
            Some(BranchKey::Create) => {
                let Some(target) = self
                    .app
                    .history
                    .selected_entry()
                    .map(|entry| entry.id.clone())
                else {
                    return false;
                };
                self.app.foreground = Foreground::HistoryInput(HistoryInput {
                    title: "Create branch",
                    value: String::new(),
                    kind: HistoryInputKind::CreateBranch { target },
                });
            }
            Some(BranchKey::Rename) => {
                let Some(branch) = self
                    .app
                    .history
                    .branches
                    .entries
                    .get(self.app.history.branches.selected)
                    .filter(|branch| branch.is_local)
                else {
                    return false;
                };
                self.app.foreground = Foreground::HistoryInput(HistoryInput {
                    title: "Rename branch",
                    value: branch.name.clone(),
                    kind: HistoryInputKind::RenameBranch {
                        reference: branch.reference.clone(),
                    },
                });
            }
            Some(BranchKey::Delete) => {
                let Some(branch) = self
                    .app
                    .history
                    .branches
                    .entries
                    .get(self.app.history.branches.selected)
                    .filter(|branch| branch.is_local && !branch.is_head)
                else {
                    return false;
                };
                self.app.show_confirmation(Confirmation {
                    title: "Delete branch",
                    prompt: format!(
                        "Delete {} at {}? Recover with: git branch {} {}",
                        branch.name,
                        crate::repository::path::short_commit(&branch.id),
                        branch.name,
                        branch.id
                    ),
                    action: ConfirmAction::Mutation(Mutation::DeleteBranch {
                        reference: branch.reference.clone(),
                        observed_tip: branch.id.clone(),
                    }),
                });
            }
            Some(BranchKey::Move(_)) | None => return false,
        }
        true
    }

    fn checkout_selected_branch(&mut self) -> bool {
        let branches = &self.app.history.branches;
        let Some(branch) = branches.entries.get(branches.selected) else {
            return false;
        };
        let checkout = |branch: &BranchEntry| Mutation::CheckoutBranch {
            selection: CheckoutSelection {
                reference: branch.reference.clone(),
                observed_tip: branch.id.clone(),
            },
        };
        if branch.is_local {
            self.send_mutation(checkout(branch));
            return true;
        }

        let name = branch
            .name
            .split_once('/')
            .map_or(branch.name.as_str(), |(_, name)| name);
        let confirmation = branches
            .entries
            .iter()
            .find(|local| local.is_local && local.name == name)
            .map_or_else(
                || Confirmation {
                    title: "Track remote branch",
                    prompt: format!("Create and check out local branch {name}?"),
                    action: ConfirmAction::Mutation(Mutation::CreateBranch {
                        name: name.to_owned(),
                        target: branch.id.clone(),
                        checkout: true,
                        upstream: Some(branch.reference.clone()),
                    }),
                },
                |local| {
                    let tip = crate::repository::path::short_commit(&local.id);
                    Confirmation {
                        title: "Check out local branch",
                        prompt: format!("Check out existing local branch {name} at {tip}?"),
                        action: ConfirmAction::Mutation(checkout(local)),
                    }
                },
            );
        self.app.show_confirmation(confirmation);
        true
    }

    pub(in crate::app) fn request_branches(&mut self) {
        // A full queue is reported by `queue_repository`; the next refresh asks again.
        self.offer_read(Command::Branches {
            generation: self.app.refresh.generation,
        });
    }

    /// Installs the current refresh's branch list, keeping the selected branch if it remains.
    pub(in crate::app) fn complete_branches(
        &mut self,
        generation: u64,
        entries: RepositoryResult<Vec<BranchEntry>>,
    ) -> bool {
        if generation != self.app.refresh.generation {
            return false;
        }
        match entries {
            Ok(entries) => {
                let selected = self
                    .app
                    .history
                    .branches
                    .entries
                    .get(self.app.history.branches.selected)
                    .map(|branch| branch.reference.clone());
                self.app.history.branches.entries = entries;
                self.app.history.branches.selected = selected
                    .and_then(|reference| {
                        self.app
                            .history
                            .branches
                            .entries
                            .iter()
                            .position(|branch| branch.reference == reference)
                    })
                    .unwrap_or(0)
                    .min(self.app.history.branches.entries.len().saturating_sub(1));
            }
            Err(error) => self.app.chrome.message = Some(error_summary(&error)),
        }
        true
    }

    pub(in crate::app) fn select_branch_query(&mut self, query: &str) {
        if query.is_empty() {
            return;
        }
        if let Some(index) = self
            .app
            .history
            .branches
            .entries
            .iter()
            .position(|branch| branch.name.to_lowercase().contains(&query.to_lowercase()))
        {
            self.app.history.branches.selected = index;
        }
    }

    fn move_branch_match(&mut self, amount: isize) -> bool {
        let query = self.app.history.branches.query.as_str();
        if query.is_empty() || self.app.history.branches.entries.is_empty() {
            return false;
        }
        let matches = self
            .app
            .history
            .branches
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, branch)| {
                branch
                    .name
                    .to_lowercase()
                    .contains(&query.to_lowercase())
                    .then_some(index)
            })
            .collect::<Vec<_>>();
        let Some(position) = matches
            .iter()
            .position(|index| *index == self.app.history.branches.selected)
        else {
            return false;
        };
        let next = position.saturating_add_signed(amount);
        let Some(&selected) = matches.get(next).or_else(|| matches.last()) else {
            return false;
        };
        self.app.history.branches.selected = selected;
        true
    }
}
