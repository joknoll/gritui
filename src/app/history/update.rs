use super::PageLoad;
use crate::app::keymap;
use crate::app::keymap::HistoryKey;
use crate::app::keymap::LineKey;
use crate::app::keymap::MenuKey;
use crate::app::keymap::Nav;
use crate::app::keymap::TextEdit;
use crate::app::{
    history::{
        HistoryAction, HistoryFocus, HistoryInput, HistoryInputKind,
        graph::{Graph, GraphCommit},
    },
    input::Foreground,
    operations::{ConfirmAction, Confirmation},
    update::Reducer,
};
use crate::report::error_summary;
use crate::repository::{
    Command, HistoryCursor, HistoryPage, Mutation, RepositoryResult, ResetKind,
};
use crossterm::event::KeyEvent;

/// Commits moved by PageUp/PageDown in the History list.
const PAGE_ROWS: usize = 10;

impl Reducer<'_> {
    pub(in crate::app) fn handle_history_key(&mut self, key: KeyEvent) -> bool {
        if self.app.history.branches.open {
            return self.handle_branch_key(key);
        }
        if self.app.history.detail.open {
            return self.handle_history_detail_key(key);
        }
        let action = keymap::history(key);
        if matches!(action, Some(HistoryKey::Open)) && !self.app.history.entries.is_empty() {
            self.app.history.detail.open = true;
            self.app.history.detail.focus = HistoryFocus::Files;
            self.app.diff.fullscreen = false;
            self.app.chrome.pending_g = false;
            self.request_history_diff();
            return true;
        }
        let old = self.app.history.selected;
        let last = self.app.history.entries.len().saturating_sub(1);
        match action {
            Some(HistoryKey::Branches) => {
                self.app.history.branches.open = true;
                self.request_branches();
                return true;
            }
            Some(HistoryKey::Search) => {
                self.app.foreground = Foreground::HistoryInput(HistoryInput {
                    title: "Search history",
                    value: self.app.history.query.clone(),
                    kind: HistoryInputKind::Search,
                });
                return true;
            }
            Some(HistoryKey::NextMatch) => return self.move_history_match(1),
            Some(HistoryKey::PreviousMatch) => return self.move_history_match(-1),
            Some(HistoryKey::ClearSearch) if !self.app.history.query.is_empty() => {
                self.app.history.query.clear();
                self.app.history.matches.clear();
                self.app.history.match_index = 0;
                return true;
            }
            Some(HistoryKey::Actions) => {
                self.app.foreground = Foreground::HistoryActions(HistoryAction::Reword);
                return true;
            }
            Some(HistoryKey::Move(Nav::Down)) => {
                self.app.history.selected = self.app.history.selected.saturating_add(1).min(last);
            }
            Some(HistoryKey::Move(Nav::Up)) => {
                self.app.history.selected = self.app.history.selected.saturating_sub(1);
            }
            Some(HistoryKey::Move(Nav::PageDown)) => {
                self.app.history.selected = self
                    .app
                    .history
                    .selected
                    .saturating_add(PAGE_ROWS)
                    .min(last);
            }
            Some(HistoryKey::Move(Nav::PageUp)) => {
                self.app.history.selected = self.app.history.selected.saturating_sub(PAGE_ROWS);
            }
            Some(HistoryKey::Move(Nav::Bottom)) => self.app.history.selected = last,
            Some(HistoryKey::Move(Nav::GPrefix)) if self.app.chrome.pending_g => {
                self.app.history.selected = 0;
                self.app.chrome.pending_g = false;
            }
            Some(HistoryKey::Move(Nav::GPrefix)) => {
                self.app.chrome.pending_g = true;
                return true;
            }
            Some(HistoryKey::Reword) => return self.edit_history_message(),
            Some(
                HistoryKey::Open
                | HistoryKey::ClearSearch
                | HistoryKey::Move(Nav::Top | Nav::Left | Nav::Right),
            )
            | None => {
                self.app.chrome.pending_g = false;
                return false;
            }
        }
        self.app.chrome.pending_g = false;
        let changed = old != self.app.history.selected;
        if changed {
            self.sync_history_tree();
            self.app.history.restore = if self.app.history.page == PageLoad::Loading
                && self.app.history.cursor.is_none()
            {
                self.app
                    .history
                    .entries
                    .get(self.app.history.selected)
                    .map(|entry| entry.id.clone())
            } else {
                None
            };
            self.app.history.reword_index = None;
        }
        if self.app.history.selected.saturating_add(40) >= self.app.history.entries.len() {
            self.request_history();
        }
        changed
    }

    pub(in crate::app) fn handle_history_input_key(&mut self, key: KeyEvent) -> bool {
        if !matches!(self.app.foreground, Foreground::HistoryInput(_)) {
            return false;
        }
        let action = keymap::line_input(key);
        if matches!(action, Some(LineKey::Cancel)) {
            self.app.foreground = Foreground::None;
            return true;
        }
        if matches!(action, Some(LineKey::Submit)) {
            let Foreground::HistoryInput(input) = std::mem::take(&mut self.app.foreground) else {
                return false;
            };
            let value = input.value.trim().to_owned();
            match input.kind {
                kind @ (HistoryInputKind::Search | HistoryInputKind::BranchSearch) => {
                    self.apply_history_query(&kind, value);
                }
                HistoryInputKind::CreateBranch { target } if !value.is_empty() => {
                    self.app.show_confirmation(Confirmation {
                        title: "Create branch",
                        prompt: format!(
                            "Create {value} at {} and check it out?",
                            crate::repository::path::short_commit(&target)
                        ),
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
                HistoryInputKind::CreateBranch { .. } | HistoryInputKind::RenameBranch { .. } => {}
            }
            return true;
        }
        let Foreground::HistoryInput(input) = &mut self.app.foreground else {
            return false;
        };
        match action {
            Some(LineKey::Edit(TextEdit::Insert(character))) => input.value.push(character),
            Some(LineKey::Edit(TextEdit::Backspace)) => {
                input.value.pop();
            }
            _ => return false,
        }
        let (kind, value) = (input.kind.clone(), input.value.clone());
        self.apply_history_query(&kind, value);
        true
    }

    /// Runs a commit or branch search as its query is typed, pasted or submitted.
    pub(in crate::app) fn apply_history_query(&mut self, kind: &HistoryInputKind, query: String) {
        match kind {
            HistoryInputKind::Search => self.update_history_search(query),
            HistoryInputKind::BranchSearch => {
                self.select_branch_query(&query);
                self.app.history.branches.query = query;
            }
            HistoryInputKind::CreateBranch { .. } | HistoryInputKind::RenameBranch { .. } => {}
        }
    }

    pub(in crate::app) fn handle_history_action_key(&mut self, key: KeyEvent) -> bool {
        let Foreground::HistoryActions(selected) = &mut self.app.foreground else {
            return false;
        };
        let action = match keymap::menu(key) {
            Some(MenuKey::Close) => {
                self.app.foreground = Foreground::None;
                return true;
            }
            Some(MenuKey::Down) => {
                *selected = selected.adjacent(true);
                return true;
            }
            Some(MenuKey::Up) => {
                *selected = selected.adjacent(false);
                return true;
            }
            Some(MenuKey::Choose) => *selected,
            Some(MenuKey::Pick(index)) => {
                let Some(&action) = HistoryAction::ALL.get(index) else {
                    return false;
                };
                action
            }
            None => return false,
        };
        self.app.foreground = Foreground::None;
        self.run_history_action(action)
    }

    /// Applies a reply to `request_history` if it answers the page still loading.
    pub(in crate::app) fn complete_history_page(
        &mut self,
        generation: u64,
        cursor: Option<HistoryCursor>,
        page: RepositoryResult<HistoryPage>,
    ) -> bool {
        if generation != self.app.refresh.generation
            || self.app.history.generation != Some(generation)
            || self.app.history.page != PageLoad::Loading
            || cursor != self.app.history.cursor
        {
            return false;
        }
        self.app.history.page = PageLoad::Idle;
        match page {
            Ok(page) => self.append_history_page(cursor, page),
            Err(error) => self.app.chrome.message = Some(error_summary(&error)),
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
        if generation != self.app.refresh.generation || query != self.app.history.query {
            return false;
        }
        match ids {
            Ok(ids) => {
                self.app.history.matches = ids;
                self.app.history.match_index = 0;
                self.select_history_match();
            }
            Err(error) => self.app.chrome.message = Some(error_summary(&error)),
        }
        true
    }

    fn append_history_page(&mut self, cursor: Option<HistoryCursor>, page: HistoryPage) {
        let previous_selection = self.app.history.selected;
        if cursor.is_none() {
            self.app.history.entries.clear();
            self.app.history.graph.clear();
            self.app.history.lanes = Graph::default();
            self.app.history.selected = 0;
        }
        let rows = self
            .app
            .history
            .lanes
            .append(page.entries.iter().map(|entry| GraphCommit {
                id: &entry.id,
                parents: &entry.parents,
            }));
        self.app.history.graph.extend(rows);
        if let Some(id) = &self.app.history.restore
            && let Some(index) = page.entries.iter().position(|entry| &entry.id == id)
            && let Some(selected) = self.app.history.entries.len().checked_add(index)
        {
            self.app.history.selected = selected;
            self.app.history.restore = None;
        }
        self.app.history.entries.extend(page.entries);
        self.app.history.cursor = page.next;
        self.app.history.page = if page.next.is_none() {
            PageLoad::Exhausted
        } else {
            PageLoad::Idle
        };
        if let Some(index) = self.app.history.reword_index
            && (index < self.app.history.entries.len()
                || self.app.history.page == PageLoad::Exhausted)
        {
            self.app.history.selected = index.min(self.app.history.entries.len().saturating_sub(1));
            self.app.history.reword_index = None;
        }
        if self.app.history.page == PageLoad::Exhausted {
            self.app.history.restore = None;
        }
        if cursor.is_none() || self.app.history.selected != previous_selection {
            self.sync_history_tree();
        }
        if !self.app.history.query.is_empty() {
            self.select_history_match();
        }
        if self.app.history.restore.is_some() || self.app.history.reword_index.is_some() {
            self.request_history();
        }
    }

    /// Requests the next History page, or the first page of a newer refresh generation.
    /// Only an admitted first page publishes that generation; a full queue leaves the list
    /// stale, so the Status reply for the same generation still retries it.
    pub(in crate::app) fn request_history(&mut self) {
        if self.app.history.generation != Some(self.app.refresh.generation) {
            self.app.history.page = PageLoad::Idle;
            self.app.history.cursor = None;

            if self.app.history.restore.is_none() && self.app.history.reword_index.is_none() {
                self.app.history.restore = self
                    .app
                    .history
                    .entries
                    .get(self.app.history.selected)
                    .map(|entry| entry.id.clone());
            }
        }
        if self.app.history.page != PageLoad::Idle {
            return;
        }
        if self
            .queue_repository(Command::History {
                generation: self.app.refresh.generation,
                cursor: self.app.history.cursor,
            })
            .is_ok()
        {
            self.app.history.generation = Some(self.app.refresh.generation);
            self.app.history.page = PageLoad::Loading;
        }
    }

    pub(in crate::app) fn update_history_search(&mut self, query: String) {
        self.app.history.query.clone_from(&query);
        if query.is_empty() {
            self.app.history.matches.clear();
            self.app.history.match_index = 0;
        } else {
            // A full queue is reported by `queue_repository`; typing again retries.
            self.offer_read(Command::HistorySearch {
                generation: self.app.refresh.generation,
                query,
            });
        }
    }

    pub(in crate::app) fn select_history_match(&mut self) {
        let Some(id) = self.app.history.matches.get(self.app.history.match_index) else {
            return;
        };
        if let Some(index) = self
            .app
            .history
            .entries
            .iter()
            .position(|entry| &entry.id == id)
        {
            self.app.history.restore = None;
            self.app.history.reword_index = None;
            if self.app.history.selected != index {
                self.app.history.selected = index;
                self.sync_history_tree();
            }
        } else {
            self.request_history();
        }
    }

    fn move_history_match(&mut self, amount: isize) -> bool {
        let Some(last) = self.app.history.matches.len().checked_sub(1) else {
            return false;
        };
        self.app.history.match_index = self
            .app
            .history
            .match_index
            .saturating_add_signed(amount)
            .min(last);
        self.select_history_match();
        true
    }

    fn run_history_action(&mut self, action: HistoryAction) -> bool {
        let Some(entry) = self
            .app
            .history
            .entries
            .get(self.app.history.selected)
            .cloned()
        else {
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
        let head = self
            .app
            .history
            .branches
            .entries
            .iter()
            .find(|branch| branch.is_head);
        let target = entry.id;
        let soft = matches!(action, HistoryAction::SoftReset);
        let Some(head) = head.filter(|branch| branch.is_local) else {
            self.request_branches();
            let mode = if soft { "soft reset" } else { "mixed reset" };
            self.app.chrome.message = Some(format!("{mode} requires an attached local branch"));
            return true;
        };
        let short = crate::repository::path::short_commit(&target);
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
        let mutation = Mutation::Reset {
            kind: if soft {
                ResetKind::Soft
            } else {
                ResetKind::Mixed
            },
            target,
            branch: head.reference.clone(),
            observed_tip: head.id.clone(),
        };
        self.app.show_confirmation(Confirmation {
            title: "Reset branch",
            prompt,
            action: ConfirmAction::Mutation(mutation),
        });
        true
    }
}
