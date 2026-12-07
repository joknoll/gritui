use crossterm::event::KeyEvent;

use super::{BranchReview, LoadedPreview, Preview, PreviewContent};
use crate::app::{
    SyntaxTarget, View, diff,
    keymap::{self, BranchReviewKey, Nav},
    update::Reducer,
};
use crate::highlight::StyledSpan;
use crate::paths::MoveSelection;
use crate::report::error_summary;
use crate::repository::{Command, Comparison, FileDiff, RepositoryResult};

const DIFF_PAGE_ROWS: isize = 10;
const NO_PAGE_METRICS: usize = 10;
const HORIZONTAL_STEP: usize = 4;

impl Reducer<'_> {
    pub(in crate::app::history) fn open_branch_review(&mut self) -> bool {
        let branches = &self.app.history.branches;
        let Some(branch) = branches.entries.get(branches.selected) else {
            return false;
        };
        if branch.is_head {
            self.app.chrome.message = Some("Select another branch to compare with HEAD".into());
            return true;
        }
        let review = &mut self.app.history.branch_review;
        if review.base != branch.reference {
            *review = BranchReview {
                revision: review.revision,
                base: branch.reference.clone(),
                ..BranchReview::default()
            };
        }
        review.open = true;
        self.app.chrome.pending_g = false;
        self.invalidate_branch_review();
        true
    }

    pub(in crate::app) fn invalidate_branch_review(&mut self) {
        let review = &mut self.app.history.branch_review;
        if !review.open {
            return;
        }
        // A newly observed ref change makes a queued comparison obsolete, not a loaded
        // immutable file preview. Keep the latter until the new list is available.
        review.request = None;
        review.reload = true;
        self.retry_branch_review();
    }

    pub(in crate::app) fn retry_branch_review(&mut self) {
        let review = &self.app.history.branch_review;
        if self.app.view != View::History || !review.open || !self.has_repository_capacity() {
            return;
        }
        if !review.reload {
            self.request_branch_review_diff();
            return;
        }
        let revision = review.revision.wrapping_add(1);
        let base = review.base.clone();
        if self
            .queue_repository(Command::BranchComparison { revision, base })
            .is_ok()
        {
            let review = &mut self.app.history.branch_review;
            review.revision = revision;
            review.request = Some(revision);
            review.reload = false;
            review.error = None;
        }
    }

    pub(in crate::app) fn complete_branch_comparison(
        &mut self,
        revision: u64,
        result: RepositoryResult<Comparison>,
    ) -> bool {
        let review = &mut self.app.history.branch_review;
        if !review.open || review.request != Some(revision) {
            return false;
        }
        review.request = None;
        match result {
            Ok(comparison) => review.install(comparison),
            Err(error) => {
                review.bounds = None;
                review.preview = None;
                review.diff_focus = false;
                review.error = Some(error_summary(&error));
            }
        }
        self.retry_branch_review();
        self.app.view == View::History
    }

    fn request_branch_review_diff(&mut self) {
        let review = &mut self.app.history.branch_review;
        let Some((_, file)) = review
            .tree
            .selected_file()
            .filter(|_| review.bounds.is_some())
        else {
            review.preview = None;
            return;
        };
        if review
            .preview
            .as_ref()
            .is_some_and(|preview| &preview.file == file)
        {
            return;
        }
        review.preview = None;
        let revision = review.revision.wrapping_add(1);
        let file = file.clone();
        if self.has_repository_capacity()
            && self
                .queue_repository(Command::BranchComparisonDiff {
                    revision,
                    file: Box::new(file.clone()),
                })
                .is_ok()
        {
            let review = &mut self.app.history.branch_review;
            review.revision = revision;
            review.preview = Some(Preview {
                file,
                content: PreviewContent::Loading,
                selected: 0,
                horizontal: 0,
                revision,
            });
        }
    }

    pub(in crate::app) fn complete_branch_comparison_diff(
        &mut self,
        revision: u64,
        result: RepositoryResult<FileDiff>,
    ) -> bool {
        let review = &mut self.app.history.branch_review;
        let Some(preview) = review.preview.as_mut().filter(|preview| {
            preview.revision == revision && matches!(preview.content, PreviewContent::Loading)
        }) else {
            return false;
        };
        preview.content = match result {
            Ok(file) => {
                self.effects
                    .push(crate::app::Effect::Highlight(diff::syntax_job(
                        SyntaxTarget::BranchComparison { revision },
                        preview.file.path(),
                        &file,
                    )));
                PreviewContent::Loaded(Box::new(LoadedPreview {
                    max_width: diff::max_line_width(&file),
                    emphasis: diff::prepare_emphasis(&file),
                    diff: file,
                    syntax: Vec::new(),
                }))
            }
            Err(error) => PreviewContent::Failed(error_summary(&error)),
        };
        review.open && self.app.view == View::History
    }

    pub(in crate::app) fn apply_branch_comparison_syntax(
        &mut self,
        revision: u64,
        syntax: Vec<Vec<StyledSpan>>,
    ) -> bool {
        let review = &mut self.app.history.branch_review;
        let Some(preview) = review
            .preview
            .as_mut()
            .filter(|preview| preview.revision == revision)
        else {
            return false;
        };
        let PreviewContent::Loaded(loaded) = &mut preview.content else {
            return false;
        };
        loaded.syntax = syntax;
        review.open && self.app.view == View::History
    }

    pub(in crate::app::history) fn handle_branch_review_key(&mut self, key: KeyEvent) -> bool {
        let Some(action) = keymap::branch_review(key) else {
            return false;
        };
        let pending_g = std::mem::take(&mut self.app.chrome.pending_g);
        let review = &mut self.app.history.branch_review;
        let has_file = review.bounds.is_some() && review.tree.selected_file().is_some();
        match action {
            BranchReviewKey::Back => {
                if review.diff_focus {
                    review.diff_focus = false;
                } else {
                    review.open = false;
                    review.request = None;
                    review.reload = false;
                }
                true
            }
            BranchReviewKey::SwitchPane => {
                if !has_file {
                    return false;
                }
                review.diff_focus = !review.diff_focus;
                true
            }
            BranchReviewKey::Open if review.diff_focus => false,
            BranchReviewKey::Open | BranchReviewKey::Move(Nav::Right)
                if has_file && !review.diff_focus =>
            {
                review.diff_focus = true;
                true
            }
            BranchReviewKey::Open => self.move_branch_review_tree(MoveSelection::Right),
            BranchReviewKey::Reload => {
                self.invalidate_branch_review();
                true
            }
            BranchReviewKey::ToggleViewed => review.toggle_viewed(),
            BranchReviewKey::Move(Nav::GPrefix) if !pending_g => {
                self.app.chrome.pending_g = true;
                true
            }
            BranchReviewKey::Move(nav) if review.diff_focus => review
                .preview
                .as_mut()
                .is_some_and(|preview| preview.move_cursor(nav)),
            BranchReviewKey::Move(nav) => {
                let height = self.metrics.history_tree_height.unwrap_or(NO_PAGE_METRICS);
                let movement = match nav {
                    Nav::Up => MoveSelection::Up,
                    Nav::Down => MoveSelection::Down,
                    Nav::PageUp => MoveSelection::PageUp(height),
                    Nav::PageDown => MoveSelection::PageDown(height),
                    Nav::Top | Nav::GPrefix => MoveSelection::Top,
                    Nav::Bottom => MoveSelection::End,
                    Nav::Left => MoveSelection::Left,
                    Nav::Right => MoveSelection::Right,
                };
                self.move_branch_review_tree(movement)
            }
        }
    }

    fn move_branch_review_tree(&mut self, movement: MoveSelection) -> bool {
        let review = &mut self.app.history.branch_review;
        if review.bounds.is_none() || !review.tree.move_selection(movement) {
            return false;
        }
        self.request_branch_review_diff();
        true
    }
}

impl Preview {
    fn move_cursor(&mut self, nav: Nav) -> bool {
        let PreviewContent::Loaded(loaded) = &self.content else {
            return false;
        };
        let last = loaded.diff.lines.saturating_sub(1);
        let old = (self.selected, self.horizontal);
        match nav {
            Nav::Up => self.selected = self.selected.saturating_sub(1),
            Nav::Down => self.selected = self.selected.saturating_add(1).min(last),
            Nav::PageUp => self.selected = self.selected.saturating_add_signed(-DIFF_PAGE_ROWS),
            Nav::PageDown => {
                self.selected = self
                    .selected
                    .saturating_add_signed(DIFF_PAGE_ROWS)
                    .min(last);
            }
            Nav::Top | Nav::GPrefix => self.selected = 0,
            Nav::Bottom => self.selected = last,
            Nav::Left => self.horizontal = self.horizontal.saturating_sub(HORIZONTAL_STEP),
            Nav::Right => {
                self.horizontal = self
                    .horizontal
                    .saturating_add(HORIZONTAL_STEP)
                    .min(loaded.max_width);
            }
        }
        (self.selected, self.horizontal) != old
    }
}
