use super::PageLoad;
use crate::app::{
    App, Command, ConfirmAction, Confirmation, EditTarget, Effect, HistoryAction, HistoryCursor,
    HistoryFocus, HistoryInput, HistoryInputKind, HistoryPage, KeyCode, KeyEvent, KeyModifiers,
    MoveSelection, Mutation, Path, View, history_graph,
};
use crate::repository::CheckoutSelection;

impl App {
    pub(in crate::app) fn handle_history_detail_key(&mut self, key: KeyEvent) -> bool {
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            self.history.focus = match (self.history.focus, key.code == KeyCode::BackTab) {
                (HistoryFocus::Files, false) | (HistoryFocus::Commit, true) => HistoryFocus::Diff,
                (HistoryFocus::Diff, false) | (HistoryFocus::Files, true) => HistoryFocus::Commit,
                _ => HistoryFocus::Files,
            };
            self.diff_fullscreen = false;
            self.pending_g = false;
            if self.history.focus == HistoryFocus::Diff {
                self.request_history_diff();
            }
            return true;
        }
        if self.history.focus == HistoryFocus::Diff {
            return self.handle_history_diff_key(key);
        }
        if key.code == KeyCode::Esc {
            if self.history.focus == HistoryFocus::Commit {
                self.history.focus = HistoryFocus::Files;
            } else {
                self.history.detail = false;
            }
            self.pending_g = false;
            return true;
        }
        if key.code == KeyCode::Char('r') {
            return self.edit_history_message();
        }
        let pending_g = std::mem::take(&mut self.pending_g);
        if self.history.focus == HistoryFocus::Commit {
            let (height, max_scroll) = self.metrics.history_commit_viewport;
            let old = self.history.commit_scroll;
            let page = height.saturating_sub(1).max(1);
            self.history.commit_scroll = match key.code {
                KeyCode::Down | KeyCode::Char('j') => old.saturating_add(1),
                KeyCode::Up | KeyCode::Char('k') => old.saturating_sub(1),
                KeyCode::PageDown => old.saturating_add(page),
                KeyCode::PageUp => old.saturating_sub(page),
                KeyCode::Home => 0,
                KeyCode::End | KeyCode::Char('G') => max_scroll,
                KeyCode::Char('g') if pending_g => 0,
                KeyCode::Char('g') => {
                    self.pending_g = true;
                    return true;
                }
                _ => return false,
            }
            .min(max_scroll);
            return self.history.commit_scroll != old;
        }
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.move_history_file(MoveSelection::Down),
            KeyCode::Up | KeyCode::Char('k') => self.move_history_file(MoveSelection::Up),
            KeyCode::PageDown => self.move_history_file(MoveSelection::PageDown),
            KeyCode::PageUp => self.move_history_file(MoveSelection::PageUp),
            KeyCode::Home => self.move_history_file(MoveSelection::Top),
            KeyCode::End | KeyCode::Char('G') => self.move_history_file(MoveSelection::End),
            KeyCode::Char('g') if pending_g => self.move_history_file(MoveSelection::Top),
            KeyCode::Char('g') => {
                self.pending_g = true;
                true
            }
            KeyCode::Left | KeyCode::Char('h') => self.move_history_file(MoveSelection::Left),
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Enter => {
                if self.history.tree.selected_file().is_some() {
                    self.request_history_diff();
                    self.history.focus = HistoryFocus::Diff;
                    true
                } else {
                    self.move_history_file(MoveSelection::Right)
                }
            }
            _ => false,
        }
    }

    pub(in crate::app) fn ensure_history_file_selected(&mut self) {
        if self.history.tree.selected_file().is_none()
            && let Some(path) = self
                .history
                .entries
                .get(self.history.selected)
                .and_then(|entry| entry.files.first())
                .map(|file| file.path.clone())
        {
            self.history.tree.select_file(Path::new(&path));
        }
    }

    pub(in crate::app) fn clear_history_diff(&mut self) {
        if self.view == View::History || self.history.diff.is_some() {
            self.diff = None;
            self.diff_key = None;
            self.syntax.clear();
            self.emphasis.clear();
            self.diff_selected = 0;
            self.diff_horizontal = 0;
            self.visual_anchor = None;
            self.active_note = None;
            self.pending_note_delete = false;
        }
        self.history.diff = None;
        self.history.diff_request = None;
    }

    pub(in crate::app) fn handle_history_key(&mut self, key: KeyEvent) -> bool {
        if self.history.branches_open {
            return self.handle_branch_key(key);
        }
        if self.history.detail {
            return self.handle_history_detail_key(key);
        }
        if matches!(key.code, KeyCode::Enter | KeyCode::Char('l'))
            && !self.history.entries.is_empty()
        {
            self.history.detail = true;
            self.history.focus = HistoryFocus::Files;
            self.diff_fullscreen = false;
            self.pending_g = false;
            self.request_history_diff();
            return true;
        }
        let old = self.history.selected;
        match key.code {
            KeyCode::Char('b') => {
                self.history.branches_open = true;
                self.request_branches();
                return true;
            }
            KeyCode::Char('/') => {
                self.history.input = Some(HistoryInput {
                    title: "Search history",
                    value: self.history.query.clone(),
                    kind: HistoryInputKind::Search,
                });
                return true;
            }
            KeyCode::Char('n') => return self.move_history_match(1),
            KeyCode::Char('N') => return self.move_history_match(-1),
            KeyCode::Esc if !self.history.query.is_empty() => {
                self.history.query.clear();
                self.history.matches.clear();
                self.history.match_index = 0;
                return true;
            }
            KeyCode::Char('a') => {
                self.history.actions = Some((
                    vec![
                        HistoryAction::Reword,
                        HistoryAction::Revert,
                        HistoryAction::Undo,
                        HistoryAction::Uncommit,
                        HistoryAction::SoftReset,
                        HistoryAction::MixedReset,
                    ],
                    0,
                ));
                return true;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.history.selected = self
                    .history
                    .selected
                    .saturating_add(1)
                    .min(self.history.entries.len().saturating_sub(1));
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.history.selected = self.history.selected.saturating_sub(1);
            }
            KeyCode::PageDown => {
                self.history.selected = self
                    .history
                    .selected
                    .saturating_add(10)
                    .min(self.history.entries.len().saturating_sub(1));
            }
            KeyCode::PageUp => self.history.selected = self.history.selected.saturating_sub(10),
            KeyCode::Char('G') => {
                self.history.selected = self.history.entries.len().saturating_sub(1);
            }
            KeyCode::Char('g') if self.pending_g => {
                self.history.selected = 0;
                self.pending_g = false;
            }
            KeyCode::Char('g') => {
                self.pending_g = true;
                return true;
            }
            KeyCode::Char('r') => return self.edit_history_message(),
            _ => {
                self.pending_g = false;
                return false;
            }
        }
        if key.code != KeyCode::Char('g') {
            self.pending_g = false;
        }
        let changed = old != self.history.selected;
        if changed {
            self.sync_history_tree();
            self.history.restore =
                if self.history.page == PageLoad::Loading && self.history.cursor.is_none() {
                    self.history
                        .entries
                        .get(self.history.selected)
                        .map(|entry| entry.id.clone())
                } else {
                    None
                };
            self.history.reword_index = None;
        }
        if self.history.selected.saturating_add(40) >= self.history.entries.len() {
            self.request_history();
        }
        changed
    }

    pub(in crate::app) fn handle_history_diff_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc => {
                if self.diff_fullscreen {
                    self.diff_fullscreen = false;
                } else {
                    self.history.focus = HistoryFocus::Files;
                }
                true
            }
            KeyCode::Char('l') => {
                self.diff_fullscreen = true;
                true
            }
            KeyCode::Char('o') => self.open_selected_file(),
            KeyCode::Char('r') => self.edit_history_message(),
            KeyCode::Down | KeyCode::Char('j') => self.move_diff_selection(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_diff_selection(-1),
            KeyCode::PageDown => self.move_diff_selection(10),
            KeyCode::PageUp => self.move_diff_selection(-10),
            KeyCode::Char('n') => self.open_note(false),
            KeyCode::Char('N') => self.open_note(true),
            KeyCode::Char('C') => self.open_file_note(),
            KeyCode::Char('v') => {
                self.visual_anchor = self.visual_anchor.xor(Some(self.diff_selected));
                true
            }
            KeyCode::Char('e') => self.edit_selected_note(),
            KeyCode::Char('E') => self.edit_note_externally(),
            KeyCode::Char('u') => {
                self.review.undo();
                true
            }
            KeyCode::Char('y') => self.copy_review(),
            _ => false,
        }
    }

    pub(in crate::app) fn handle_branch_key(&mut self, key: KeyEvent) -> bool {
        let len = self.history.branches.len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('b') => self.history.branches_open = false,
            KeyCode::Down | KeyCode::Char('j') => {
                self.history.branch_selected = self
                    .history
                    .branch_selected
                    .saturating_add(1)
                    .min(len.saturating_sub(1));
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.history.branch_selected = self.history.branch_selected.saturating_sub(1);
            }
            KeyCode::Char('/') => {
                self.history.input = Some(HistoryInput {
                    title: "Search branches",
                    value: String::new(),
                    kind: HistoryInputKind::BranchSearch,
                });
            }
            KeyCode::Char('n') => return self.move_branch_match(1),
            KeyCode::Char('N') => return self.move_branch_match(-1),
            KeyCode::Enter => {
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
                    self.confirmation = Some(Confirmation {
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
            KeyCode::Char('c') => {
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
            KeyCode::Char('r') => {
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
            KeyCode::Char('d') => {
                let Some(branch) = self
                    .history
                    .branches
                    .get(self.history.branch_selected)
                    .filter(|branch| branch.is_local && !branch.is_head)
                else {
                    return false;
                };
                self.confirmation = Some(Confirmation {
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
                    }),
                });
            }
            _ => return false,
        }
        true
    }

    pub(in crate::app) fn handle_history_input_key(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Esc {
            self.history.input = None;
            return true;
        }
        if key.code == KeyCode::Enter {
            let Some(input) = self.history.input.take() else {
                return false;
            };
            let value = input.value.trim().to_owned();
            match input.kind {
                HistoryInputKind::Search => self.update_history_search(value),
                HistoryInputKind::BranchSearch => {
                    self.history.branch_query.clone_from(&value);
                    self.select_branch_query(&value);
                }
                HistoryInputKind::CreateBranch { target } if !value.is_empty() => {
                    self.confirmation = Some(Confirmation {
                        title: "Create branch",
                        prompt: format!("Create {value} at {} and check it out?", &target[..8]),
                        action: ConfirmAction::CreateBranch {
                            name: value,
                            target,
                        },
                    });
                }
                HistoryInputKind::RenameBranch { reference } if !value.is_empty() => self
                    .send_mutation(Mutation::RenameBranch {
                        reference,
                        name: value,
                    }),
                _ => {}
            }
            return true;
        }
        let Some(input) = &mut self.history.input else {
            return false;
        };
        match key.code {
            KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                input.value.push(character);
            }
            KeyCode::Backspace => {
                input.value.pop();
            }
            _ => return false,
        }
        match &input.kind {
            HistoryInputKind::Search => {
                let query = input.value.clone();
                self.update_history_search(query);
            }
            HistoryInputKind::BranchSearch => {
                let query = input.value.clone();
                self.history.branch_query.clone_from(&query);
                self.select_branch_query(&query);
            }
            _ => {}
        }
        true
    }

    pub(in crate::app) fn update_history_search(&mut self, query: String) {
        self.history.query.clone_from(&query);
        if query.is_empty() {
            self.history.matches.clear();
            self.history.match_index = 0;
        } else if self
            .queue_repository(Command::HistorySearch {
                generation: self.generation,
                query,
            })
            .is_err()
        {
            self.message = Some("repository operation queue is full".into());
        }
    }

    pub(in crate::app) fn select_history_match(&mut self) {
        let Some(id) = self.history.matches.get(self.history.match_index) else {
            return;
        };
        if let Some(index) = self
            .history
            .entries
            .iter()
            .position(|entry| &entry.id == id)
        {
            self.history.restore = None;
            self.history.reword_index = None;
            if self.history.selected != index {
                self.history.selected = index;
                self.sync_history_tree();
            }
        } else {
            self.request_history();
        }
    }

    fn move_history_match(&mut self, amount: isize) -> bool {
        if self.history.matches.is_empty() {
            return false;
        }
        self.history.match_index = self
            .history
            .match_index
            .saturating_add_signed(amount)
            .min(self.history.matches.len() - 1);
        self.select_history_match();
        true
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

    pub(in crate::app) fn handle_history_action_key(&mut self, key: KeyEvent) -> bool {
        let Some((actions, selected)) = &mut self.history.actions else {
            return false;
        };
        match key.code {
            KeyCode::Esc => {
                self.history.actions = None;
                return true;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                *selected = selected
                    .saturating_add(1)
                    .min(actions.len().saturating_sub(1));
            }
            KeyCode::Up | KeyCode::Char('k') => *selected = selected.saturating_sub(1),
            KeyCode::Enter => {
                let action = actions[*selected];
                self.history.actions = None;
                return self.run_history_action(action);
            }
            _ => return false,
        }
        true
    }

    fn run_history_action(&mut self, action: HistoryAction) -> bool {
        let Some(entry) = self.history.entries.get(self.history.selected).cloned() else {
            return false;
        };
        if matches!(action, HistoryAction::Reword) {
            return self.edit_history_message();
        }
        #[cfg(feature = "grit-read")]
        if matches!(action, HistoryAction::Revert) {
            return self.request_revert(crate::repository::RevertCommand::PreviewPrepare {
                source: entry.id,
            });
        }
        #[cfg(not(feature = "grit-read"))]
        if matches!(action, HistoryAction::Revert) {
            self.confirmation = Some(Confirmation {
                title: "Revert commit",
                prompt: format!(
                    "Create a commit reverting {} {}?",
                    &entry.id[..8],
                    entry.subject
                ),
                action: ConfirmAction::PrepareRevert(entry.id.clone()),
            });
            return true;
        }
        let head = self.history.branches.iter().find(|branch| branch.is_head);
        let target = match action {
            HistoryAction::Undo | HistoryAction::Uncommit => head
                .and_then(|branch| {
                    self.history
                        .entries
                        .iter()
                        .find(|entry| entry.id == branch.id)
                })
                .and_then(|entry| entry.parents.first())
                .cloned(),
            HistoryAction::SoftReset | HistoryAction::MixedReset => Some(entry.id.clone()),
            _ => None,
        };
        let Some(target) = target else {
            self.request_branches();
            self.message =
                Some("current branch parent is unavailable; refresh and try again".into());
            return true;
        };
        let soft = matches!(action, HistoryAction::Undo | HistoryAction::SoftReset);
        #[cfg(feature = "grit-read")]
        let Some(head) = head.filter(|branch| branch.is_local) else {
            self.request_branches();
            let mode = if soft { "soft reset" } else { "mixed reset" };
            self.message = Some(format!("{mode} requires an attached local branch"));
            return true;
        };
        let label = if soft {
            "Keep changes staged"
        } else {
            "Keep changes unstaged"
        };
        let prompt = format!(
            "Reset the current branch to {}? {label}; working files are preserved.",
            &target[..8]
        );
        #[cfg(feature = "grit-read")]
        let prompt = if soft {
            prompt
        } else {
            format!(
                "Reset to {} and unstage? Files stay as-is.\nRequires no staged changes. Soft reset keeps them.",
                &target[..8]
            )
        };
        let mutation = if soft {
            Mutation::SoftReset {
                target,
                #[cfg(feature = "grit-read")]
                branch: head.reference.clone(),
                #[cfg(feature = "grit-read")]
                observed_tip: head.id.clone(),
            }
        } else {
            Mutation::MixedReset {
                target,
                #[cfg(feature = "grit-read")]
                branch: head.reference.clone(),
                #[cfg(feature = "grit-read")]
                observed_tip: head.id.clone(),
            }
        };
        self.confirmation = Some(Confirmation {
            title: "Reset branch",
            prompt,
            action: ConfirmAction::Mutation(mutation),
        });
        true
    }

    pub(in crate::app) fn request_branches(&mut self) {
        if self
            .queue_repository(Command::Branches {
                generation: self.generation,
            })
            .is_err()
        {
            self.message = Some("repository operation queue is full".into());
        }
    }

    fn edit_history_message(&mut self) -> bool {
        let Some(entry) = self.history.entries.get(self.history.selected) else {
            return false;
        };
        if entry.parents.len() > 1 {
            self.message = Some("git history cannot reword merge commits".into());
            return true;
        }
        let Some(command) = self.external_editor.clone() else {
            self.message = Some("no editor configured; set editor, $VISUAL, or $EDITOR".into());
            return true;
        };
        self.effects.push(Effect::EditText {
            command,
            text: entry.message.clone(),
            target: EditTarget::Commit {
                id: entry.id.clone(),
                previous_message: entry.message.clone(),
            },
        });
        true
    }

    pub(in crate::app) fn move_history_file(&mut self, direction: MoveSelection) -> bool {
        let changed = self.history.tree.move_selection(direction);
        if changed {
            self.request_history_diff();
        }
        changed
    }

    pub(in crate::app) fn request_history_diff(&mut self) -> bool {
        let Some(id) = self
            .history
            .entries
            .get(self.history.selected)
            .map(|entry| entry.id.clone())
        else {
            self.clear_history_diff();
            return false;
        };
        let Some(path) = self
            .history
            .tree
            .selected_file()
            .map(|file| file.full_path_str().to_owned())
        else {
            self.clear_history_diff();
            return false;
        };
        if self.history.diff.as_ref() == Some(&(id.clone(), path.clone())) && self.diff.is_some() {
            return true;
        }
        let request = (self.generation, id.clone(), path.clone());
        if self.history.diff_request.as_ref() == Some(&request) {
            return true;
        }
        self.clear_history_diff();
        if self
            .queue_repository(Command::HistoryDiff {
                generation: self.generation,
                id,
                path,
            })
            .is_ok()
        {
            self.history.diff_request = Some(request);
            true
        } else {
            self.message = Some("repository operation queue is full".into());
            false
        }
    }

    pub(in crate::app) fn sync_history_tree(&mut self) {
        let id = self
            .history
            .entries
            .get(self.history.selected)
            .map(|entry| entry.id.clone());
        let changed = self.history.detail_id != id;
        if changed {
            self.history.detail_id = id;
            self.history.commit_scroll = 0;
            if self.history.diff.is_some() || self.history.diff_request.is_some() {
                self.clear_history_diff();
            }
        }
        let paths = self
            .history
            .entries
            .get(self.history.selected)
            .into_iter()
            .flat_map(|entry| &entry.files)
            .map(|file| Path::new(&file.path))
            .collect::<Vec<_>>();
        if let Err(error) = self.history.tree.update(&paths) {
            self.message = Some(format!("failed to build commit file tree: {error}"));
        }
        if changed {
            self.ensure_history_file_selected();
        }
        if self.history.detail && self.view == View::History {
            self.request_history_diff();
        }
    }

    pub(in crate::app) fn append_history_page(
        &mut self,
        cursor: Option<HistoryCursor>,
        page: HistoryPage,
    ) {
        let previous_selection = self.history.selected;
        if cursor.is_none() {
            self.history.entries.clear();
            self.history.graph.clear();
            self.history.lanes = history_graph::Graph::default();
            self.history.selected = 0;
        }
        let rows =
            self.history
                .lanes
                .append(page.entries.iter().map(|entry| history_graph::Commit {
                    id: &entry.id,
                    parents: &entry.parents,
                }));
        self.history.graph.extend(rows);
        if let Some(id) = &self.history.restore
            && let Some(index) = page.entries.iter().position(|entry| &entry.id == id)
        {
            self.history.selected = self.history.entries.len() + index;
            self.history.restore = None;
        }
        self.history.entries.extend(page.entries);
        self.history.cursor = page.next;
        self.history.page = if page.next.is_none() {
            PageLoad::Exhausted
        } else {
            PageLoad::Idle
        };
        if let Some(index) = self.history.reword_index
            && (index < self.history.entries.len() || self.history.page == PageLoad::Exhausted)
        {
            self.history.selected = index.min(self.history.entries.len().saturating_sub(1));
            self.history.reword_index = None;
        }
        if self.history.page == PageLoad::Exhausted {
            self.history.restore = None;
        }
        if cursor.is_none() || self.history.selected != previous_selection {
            self.sync_history_tree();
        }
        if !self.history.query.is_empty() {
            self.select_history_match();
        }
        if self.history.restore.is_some() || self.history.reword_index.is_some() {
            self.request_history();
        }
    }

    pub(in crate::app) fn request_history(&mut self) {
        if self.history.generation != Some(self.generation) {
            self.history.page = PageLoad::Idle;
            self.history.cursor = None;

            if self.history.restore.is_none() && self.history.reword_index.is_none() {
                self.history.restore = self
                    .history
                    .entries
                    .get(self.history.selected)
                    .map(|entry| entry.id.clone());
            }
            self.history.generation = Some(self.generation);
        }
        if self.history.page != PageLoad::Idle {
            return;
        }
        if self
            .queue_repository(Command::History {
                generation: self.generation,
                cursor: self.history.cursor,
            })
            .is_ok()
        {
            self.history.page = PageLoad::Loading;
        } else {
            self.message = Some("repository operation queue is full".into());
        }
    }
}
