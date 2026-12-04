use super::PageLoad;
use crate::app::keymap;
use crate::app::keymap::HistoryKey;
use crate::app::keymap::LineKey;
use crate::app::keymap::MenuKey;
use crate::app::keymap::Nav;
use crate::app::keymap::TextEdit;
use crate::app::{
    App, Effect,
    history::{
        HistoryAction, HistoryFocus, HistoryInput, HistoryInputKind,
        graph::{Graph, GraphCommit},
    },
    operations::{ConfirmAction, Confirmation},
    update::EditTarget,
};
use crate::report::error_summary;
use crate::repository::{Command, HistoryCursor, HistoryPage, Mutation, RepositoryResult};
use crossterm::event::KeyEvent;

/// Commits moved by PageUp/PageDown in the History list.
const PAGE_ROWS: usize = 10;

impl App {
    pub(in crate::app) fn handle_history_key(&mut self, key: KeyEvent) -> bool {
        if self.history.branches_open {
            return self.handle_branch_key(key);
        }
        if self.history.detail {
            return self.handle_history_detail_key(key);
        }
        let action = keymap::history(key);
        if matches!(action, Some(HistoryKey::Open)) && !self.history.entries.is_empty() {
            self.history.detail = true;
            self.history.focus = HistoryFocus::Files;
            self.diff.fullscreen = false;
            self.chrome.pending_g = false;
            self.request_history_diff();
            return true;
        }
        let old = self.history.selected;
        let last = self.history.entries.len().saturating_sub(1);
        match action {
            Some(HistoryKey::Branches) => {
                self.history.branches_open = true;
                self.request_branches();
                return true;
            }
            Some(HistoryKey::Search) => {
                self.history.input = Some(HistoryInput {
                    title: "Search history",
                    value: self.history.query.clone(),
                    kind: HistoryInputKind::Search,
                });
                return true;
            }
            Some(HistoryKey::NextMatch) => return self.move_history_match(1),
            Some(HistoryKey::PreviousMatch) => return self.move_history_match(-1),
            Some(HistoryKey::ClearSearch) if !self.history.query.is_empty() => {
                self.history.query.clear();
                self.history.matches.clear();
                self.history.match_index = 0;
                return true;
            }
            Some(HistoryKey::Actions) => {
                self.history.actions = Some((HistoryAction::ALL.to_vec(), 0));
                return true;
            }
            Some(HistoryKey::Move(Nav::Down)) => {
                self.history.selected = self.history.selected.saturating_add(1).min(last);
            }
            Some(HistoryKey::Move(Nav::Up)) => {
                self.history.selected = self.history.selected.saturating_sub(1);
            }
            Some(HistoryKey::Move(Nav::PageDown)) => {
                self.history.selected = self.history.selected.saturating_add(PAGE_ROWS).min(last);
            }
            Some(HistoryKey::Move(Nav::PageUp)) => {
                self.history.selected = self.history.selected.saturating_sub(PAGE_ROWS);
            }
            Some(HistoryKey::Move(Nav::Bottom)) => self.history.selected = last,
            Some(HistoryKey::Move(Nav::GPrefix)) if self.chrome.pending_g => {
                self.history.selected = 0;
                self.chrome.pending_g = false;
            }
            Some(HistoryKey::Move(Nav::GPrefix)) => {
                self.chrome.pending_g = true;
                return true;
            }
            Some(HistoryKey::Reword) => return self.edit_history_message(),
            Some(
                HistoryKey::Open
                | HistoryKey::ClearSearch
                | HistoryKey::Move(Nav::Top | Nav::Left | Nav::Right),
            )
            | None => {
                self.chrome.pending_g = false;
                return false;
            }
        }
        self.chrome.pending_g = false;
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

    pub(in crate::app) fn handle_history_input_key(&mut self, key: KeyEvent) -> bool {
        let action = keymap::line_input(key);
        if let Some(LineKey::Cancel) = action {
            self.history.input = None;
            return true;
        }
        if let Some(LineKey::Submit) = action {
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
                    self.operations.confirmation = Some(Confirmation {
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
        match action {
            Some(LineKey::Edit(TextEdit::Insert(character))) => input.value.push(character),
            Some(LineKey::Edit(TextEdit::Backspace)) => {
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

    pub(in crate::app) fn handle_history_action_key(&mut self, key: KeyEvent) -> bool {
        let Some((actions, selected)) = &mut self.history.actions else {
            return false;
        };
        match keymap::menu(key) {
            Some(MenuKey::Close) => {
                self.history.actions = None;
                return true;
            }
            Some(MenuKey::Down) => {
                *selected = selected
                    .saturating_add(1)
                    .min(actions.len().saturating_sub(1));
            }
            Some(MenuKey::Up) => *selected = selected.saturating_sub(1),
            Some(MenuKey::Choose) => {
                let action = actions[*selected];
                self.history.actions = None;
                return self.run_history_action(action);
            }
            None => return false,
        }
        true
    }

    /// Applies a reply to `request_history` if it answers the page still loading.
    pub(in crate::app) fn complete_history_page(
        &mut self,
        generation: u64,
        cursor: Option<HistoryCursor>,
        page: RepositoryResult<HistoryPage>,
    ) -> bool {
        if generation != self.refresh.generation
            || self.history.generation != Some(generation)
            || self.history.page != PageLoad::Loading
            || cursor != self.history.cursor
        {
            return false;
        }
        self.history.page = PageLoad::Idle;
        match page {
            Ok(page) => self.append_history_page(cursor, page),
            Err(error) => self.chrome.message = Some(error_summary(&error)),
        }
        true
    }

    /// Applies search matches if they answer the current query.
    pub(in crate::app) fn complete_history_search(
        &mut self,
        generation: u64,
        query: &str,
        ids: RepositoryResult<Vec<String>>,
    ) -> bool {
        if generation != self.refresh.generation || query != self.history.query {
            return false;
        }
        match ids {
            Ok(ids) => {
                self.history.matches = ids;
                self.history.match_index = 0;
                self.select_history_match();
            }
            Err(error) => self.chrome.message = Some(error_summary(&error)),
        }
        true
    }

    fn append_history_page(&mut self, cursor: Option<HistoryCursor>, page: HistoryPage) {
        let previous_selection = self.history.selected;
        if cursor.is_none() {
            self.history.entries.clear();
            self.history.graph.clear();
            self.history.lanes = Graph::default();
            self.history.selected = 0;
        }
        let rows = self
            .history
            .lanes
            .append(page.entries.iter().map(|entry| GraphCommit {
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

    /// Requests the next History page, or the first page of a newer refresh generation.
    /// Only an admitted first page publishes that generation; a full queue leaves the list
    /// stale, so the Status reply for the same generation still retries it.
    pub(in crate::app) fn request_history(&mut self) {
        if self.history.generation != Some(self.refresh.generation) {
            self.history.page = PageLoad::Idle;
            self.history.cursor = None;

            if self.history.restore.is_none() && self.history.reword_index.is_none() {
                self.history.restore = self
                    .history
                    .entries
                    .get(self.history.selected)
                    .map(|entry| entry.id.clone());
            }
        }
        if self.history.page != PageLoad::Idle {
            return;
        }
        if self
            .queue_repository(Command::History {
                generation: self.refresh.generation,
                cursor: self.history.cursor,
            })
            .is_ok()
        {
            self.history.generation = Some(self.refresh.generation);
            self.history.page = PageLoad::Loading;
        }
    }

    pub(in crate::app) fn update_history_search(&mut self, query: String) {
        self.history.query.clone_from(&query);
        if query.is_empty() {
            self.history.matches.clear();
            self.history.match_index = 0;
        } else {
            // A full queue is reported by `queue_repository`; typing again retries.
            let _ = self.queue_repository(Command::HistorySearch {
                generation: self.refresh.generation,
                query,
            });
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

    fn run_history_action(&mut self, action: HistoryAction) -> bool {
        let Some(entry) = self.history.entries.get(self.history.selected).cloned() else {
            return false;
        };
        if matches!(action, HistoryAction::Reword) {
            return self.edit_history_message();
        }
        if matches!(action, HistoryAction::Revert) {
            return self.request_revert(crate::repository::RevertCommand::PreviewPrepare {
                source: entry.id,
            });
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
            self.chrome.message =
                Some("current branch parent is unavailable; refresh and try again".into());
            return true;
        };
        let soft = matches!(action, HistoryAction::Undo | HistoryAction::SoftReset);
        let Some(head) = head.filter(|branch| branch.is_local) else {
            self.request_branches();
            let mode = if soft { "soft reset" } else { "mixed reset" };
            self.chrome.message = Some(format!("{mode} requires an attached local branch"));
            return true;
        };
        let short = &target[..8];
        // `git reset --mixed` replaces the index with the target tree.
        let prompt = if soft {
            format!(
                "Reset the current branch to {short}? Keep changes staged; working files are preserved."
            )
        } else {
            format!(
                "Reset the current branch and the index to {short}?\nStaged changes become unstaged; changes that are only staged are lost.\nWorking-tree files stay unchanged."
            )
        };
        let mutation = if soft {
            Mutation::SoftReset {
                target,
                branch: head.reference.clone(),
                observed_tip: head.id.clone(),
            }
        } else {
            Mutation::MixedReset {
                target,
                branch: head.reference.clone(),
                observed_tip: head.id.clone(),
            }
        };
        self.operations.confirmation = Some(Confirmation {
            title: "Reset branch",
            prompt,
            action: ConfirmAction::Mutation(mutation),
        });
        true
    }

    pub(super) fn edit_history_message(&mut self) -> bool {
        let Some(entry) = self.history.entries.get(self.history.selected) else {
            return false;
        };
        if entry.parents.len() > 1 {
            self.chrome.message = Some("git history cannot reword merge commits".into());
            return true;
        }
        let (id, message) = (entry.id.clone(), entry.message.clone());
        let Some(command) = self.editor_command() else {
            return true;
        };
        self.context.effects.push(Effect::EditText {
            command,
            text: message.clone(),
            target: EditTarget::Commit {
                id,
                previous_message: message,
            },
        });
        true
    }
}
