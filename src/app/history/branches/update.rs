use crate::app::keymap;
use crate::app::keymap::BranchKey;
use crate::app::keymap::Nav;
use crate::app::{
    App,
    history::{HistoryInput, HistoryInputKind},
    operations::{ConfirmAction, Confirmation},
};
use crate::repository::CheckoutSelection;
use crate::repository::{Command, Mutation};
use crossterm::event::KeyEvent;

impl App {
    pub(in crate::app::history) fn handle_branch_key(&mut self, key: KeyEvent) -> bool {
        let len = self.history.branches.len();
        match keymap::branches(key) {
            Some(BranchKey::Close) => self.history.branches_open = false,
            Some(BranchKey::Move(Nav::Down)) => {
                self.history.branch_selected = self
                    .history
                    .branch_selected
                    .saturating_add(1)
                    .min(len.saturating_sub(1));
            }
            Some(BranchKey::Move(Nav::Up)) => {
                self.history.branch_selected = self.history.branch_selected.saturating_sub(1);
            }
            Some(BranchKey::Search) => {
                self.history.input = Some(HistoryInput {
                    title: "Search branches",
                    value: String::new(),
                    kind: HistoryInputKind::BranchSearch,
                });
            }
            Some(BranchKey::NextMatch) => return self.move_branch_match(1),
            Some(BranchKey::PreviousMatch) => return self.move_branch_match(-1),
            Some(BranchKey::Checkout) => {
                let Some(branch) = self.history.branches.get(self.history.branch_selected) else {
                    return false;
                };
                if branch.is_local {
                    self.send_mutation(Mutation::CheckoutBranch {
                        selection: CheckoutSelection {
                            name: branch.name.clone(),
                            reference: branch.reference.clone(),
                            observed_tip: branch.id.clone(),
                        },
                    });
                } else {
                    let name = branch
                        .name
                        .split_once('/')
                        .map_or(branch.name.as_str(), |(_, name)| name)
                        .to_owned();
                    self.operations.confirmation = Some(Confirmation {
                        title: "Track remote branch",
                        prompt: format!("Create and check out local branch {name}?"),
                        action: ConfirmAction::Mutation(Mutation::CreateBranch {
                            name,
                            target: branch.id.clone(),
                            checkout: true,
                            upstream: Some(branch.reference.clone()),
                        }),
                    });
                }
            }
            Some(BranchKey::Create) => {
                let Some(target) = self
                    .history
                    .entries
                    .get(self.history.selected)
                    .map(|entry| entry.id.clone())
                else {
                    return false;
                };
                self.history.input = Some(HistoryInput {
                    title: "Create branch",
                    value: String::new(),
                    kind: HistoryInputKind::CreateBranch { target },
                });
            }
            Some(BranchKey::Rename) => {
                let Some(branch) = self
                    .history
                    .branches
                    .get(self.history.branch_selected)
                    .filter(|branch| branch.is_local)
                else {
                    return false;
                };
                self.history.input = Some(HistoryInput {
                    title: "Rename branch",
                    value: branch.name.clone(),
                    kind: HistoryInputKind::RenameBranch {
                        reference: branch.reference.clone(),
                    },
                });
            }
            Some(BranchKey::Delete) => {
                let Some(branch) = self
                    .history
                    .branches
                    .get(self.history.branch_selected)
                    .filter(|branch| branch.is_local && !branch.is_head)
                else {
                    return false;
                };
                self.operations.confirmation = Some(Confirmation {
                    title: "Delete branch",
                    prompt: format!(
                        "Delete {} at {}? Recover with: git branch {} {}",
                        branch.name,
                        &branch.id[..8],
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

    pub(in crate::app) fn request_branches(&mut self) {
        if self
            .queue_repository(Command::Branches {
                generation: self.refresh.generation,
            })
            .is_err()
        {
            self.chrome.message = Some("repository operation queue is full".into());
        }
    }

    pub(in crate::app) fn select_branch_query(&mut self, query: &str) {
        if query.is_empty() {
            return;
        }
        if let Some(index) = self
            .history
            .branches
            .iter()
            .position(|branch| branch.name.to_lowercase().contains(&query.to_lowercase()))
        {
            self.history.branch_selected = index;
        }
    }

    fn move_branch_match(&mut self, amount: isize) -> bool {
        let query = self.history.branch_query.as_str();
        if query.is_empty() || self.history.branches.is_empty() {
            return false;
        }
        let matches = self
            .history
            .branches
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
            .position(|index| *index == self.history.branch_selected)
        else {
            return false;
        };
        self.history.branch_selected = matches[position
            .saturating_add_signed(amount)
            .min(matches.len().saturating_sub(1))];
        true
    }
}
