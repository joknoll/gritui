//! Switch, checkout, reset, restore, clean, and path moves for one repository.

use crate::diff::merge_file::ConflictStyle;
use crate::error::Result;
use crate::objects::ObjectId;
use crate::porcelain::branch::TrackMode;
use crate::porcelain::checkout::{
    checkout_between_trees_with_progress, checkout_hard_to_tree_from_head_tree,
    checkout_tree_changes, CheckoutOutcome,
};
use crate::porcelain::clean::{clean_untracked_with_cancel, CleanOptions, CleanOutcome};
use crate::porcelain::paths::{
    move_path, move_paths, remove_paths, MoveOptions, MoveOutcome, RemoveOptions, RemoveOutcome,
};
use crate::porcelain::reset::{
    mixed_reset_guarded, preview_reset, reset_to_commit, soft_reset_guarded, ResetOptions,
    ResetOutcome, ResetPreview,
};
use crate::porcelain::restore::{
    conflict_style_from_config, restore_paths, RestoreOptions, RestoreOutcome,
};
use crate::porcelain::switch::{
    resolve_create_branch, resolve_revision_spec, resolve_switch_target, switch_existing_guarded,
    switch_repository, SwitchMode, SwitchOptions, SwitchOutcome,
};
use crate::progress::{poll_cancel, CancelToken, ProgressSink};
use crate::repo::Repository;

/// Checkout, switch, reset, restore, clean, and worktree path maintenance for one repository.
#[derive(Debug, Copy, Clone)]
pub struct Checkout<'repo> {
    repo: &'repo Repository,
}

impl<'repo> Checkout<'repo> {
    pub(crate) fn new(repo: &'repo Repository) -> Self {
        Self { repo }
    }

    /// Underlying repository.
    #[must_use]
    pub fn repository(&self) -> &'repo Repository {
        self.repo
    }

    /// Resolve how `switch` would treat `spec`.
    pub fn resolve_switch_target(&self, spec: &str) -> Result<SwitchMode> {
        resolve_switch_target(self.repo, spec)
    }

    /// Peel `spec` to a commit oid for detached checkout or branch starts.
    pub fn resolve_revision_spec(&self, spec: &str) -> Result<ObjectId> {
        resolve_revision_spec(self.repo, spec)
    }

    /// Resolve branch creation fields for `switch --create`.
    pub fn resolve_create_branch(
        &self,
        name: &str,
        start: Option<&str>,
        track: TrackMode,
    ) -> Result<SwitchMode> {
        resolve_create_branch(self.repo, name, start, track)
    }

    /// Switch branches or detach `HEAD`, updating the working tree when needed.
    pub fn switch(
        &self,
        opts: &SwitchOptions,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<SwitchOutcome> {
        switch_repository(self.repo, opts, progress, cancel)
    }

    /// Switch to the selected `refs/heads/*` ref only if its raw value is the observed commit.
    /// No DWIM or symbolic destination is accepted. On files and reftable, the ref-store
    /// locks protect the selected ref against other Git writers through `HEAD` publication.
    /// An attached source must also be a direct ref or an unborn branch.
    ///
    /// This operation refuses during paused operations and does not create branches. To
    /// keep a newly created branch on a checkout refusal, create it before calling this method.
    /// Passing `PostOperationHooks::Skip` suppresses both `post-index-change` and `post-checkout`.
    ///
    /// # Errors
    ///
    /// Failure to verify or reserve the refs leaves `HEAD`, the index and the worktree
    /// unchanged. Index and `HEAD` publication are separate: a late I/O error can leave
    /// either part published even when this method returns an error. No `post-checkout`
    /// hook runs on error.
    pub fn switch_existing_guarded(
        &self,
        branch_ref: &str,
        observed_tip: ObjectId,
        hooks: crate::hooks::PostOperationHooks,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<()> {
        switch_existing_guarded(self.repo, branch_ref, observed_tip, hooks, progress, cancel)
    }

    /// Align the index and tracked worktree with tree `to`, optionally diffing from `from`.
    pub fn checkout(
        &self,
        from: Option<&ObjectId>,
        to: &ObjectId,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<CheckoutOutcome> {
        checkout_between_trees_with_progress(self.repo, from, to, progress, cancel)
    }

    /// Hard-reset checkout from `head_tree` to `target_tree` (used by hard reset).
    pub fn checkout_hard_to_tree(
        &self,
        head_tree: &ObjectId,
        target_tree: &ObjectId,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<()> {
        checkout_hard_to_tree_from_head_tree(self.repo, head_tree, target_tree, progress, cancel)
    }

    /// Apply a set of tree/index path changes to the worktree.
    pub fn checkout_tree_changes(&self, changes: &[crate::diff::DiffEntry]) -> Result<()> {
        checkout_tree_changes(self.repo, changes)
    }

    /// Preview a reset without touching refs, index, or worktree.
    ///
    /// `cancel` is polled before and after the plan is computed. No progress phases are
    /// reported yet; `progress` is accepted for future use.
    ///
    /// # Errors
    ///
    /// The validation failures of [`Self::reset`], and [`crate::error::Error::Cancelled`]
    /// when `cancel` fires.
    pub fn preview_reset(
        &self,
        opts: &ResetOptions,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ResetPreview> {
        poll_cancel(progress, cancel)?;
        let preview = preview_reset(self.repo, opts)?;
        poll_cancel(progress, cancel)?;
        Ok(preview)
    }

    /// Move `HEAD` and update index/worktree per `opts`.
    pub fn reset(
        &self,
        opts: &ResetOptions,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<ResetOutcome> {
        reset_to_commit(self.repo, opts, progress, cancel)
    }

    /// Rewind the approved local branch to a strict ancestor of its observed tip.
    /// `HEAD` must still directly name `branch_ref`, which must still store `observed_tip`
    /// without dereferencing any alias. Ref locks protect both checks through publication.
    /// The index and working files are not changed. Only the branch and its reflog (when
    /// enabled) are updated; `ORIG_HEAD` and the `HEAD` reflog are left alone. No hooks run.
    ///
    /// # Errors
    ///
    /// Refuses a stale or locked ref, an invalid target, an unmerged or locked index, an
    /// active repository operation, or an unsupported ref backend. On a publication error,
    /// inspect the current branch and its reflog before retrying: a late I/O error can
    /// occur after either has been written.
    pub fn soft_reset_guarded(
        &self,
        branch_ref: &str,
        observed_tip: ObjectId,
        target: ObjectId,
    ) -> Result<()> {
        soft_reset_guarded(self.repo, branch_ref, observed_tip, target)
    }

    /// Like [`Self::soft_reset_guarded`], but also replace the current worktree's index with
    /// the target tree. No working files are modified. A split index is read normally but
    /// replaced with a self-contained index; existing shared bases are left alone.
    ///
    /// # Errors
    ///
    /// The guards of [`Self::soft_reset_guarded`] also apply here. Refuses an alternate
    /// index or an index with staged changes (including intent-to-add). Serializes the new
    /// index before moving the branch, but the branch and index publish separately. A
    /// publication error can leave the branch moved and the old index intact, as with a soft
    /// reset. Inspect HEAD, the branch reflog, and the staged changes rather than retrying.
    pub fn mixed_reset_guarded(
        &self,
        branch_ref: &str,
        observed_tip: ObjectId,
        target: ObjectId,
    ) -> Result<()> {
        mixed_reset_guarded(self.repo, branch_ref, observed_tip, target)
    }

    /// Restore paths from the index or another tree into the worktree.
    pub fn restore(
        &self,
        opts: &RestoreOptions,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<RestoreOutcome> {
        restore_paths(self.repo, opts, progress, cancel)
    }

    /// Remove untracked paths from the worktree.
    pub fn clean(
        &self,
        opts: &CleanOptions,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<CleanOutcome> {
        clean_untracked_with_cancel(self.repo, opts, progress, cancel)
    }

    /// Remove tracked paths from the index and worktree.
    ///
    /// `cancel` is polled before anything changes and while paths are collected. No
    /// progress phases are reported yet; `progress` is accepted for future use.
    ///
    /// # Errors
    ///
    /// Pathspec, blocked-removal, index and I/O failures, and
    /// [`crate::error::Error::Cancelled`] when `cancel` fires.
    pub fn remove_paths(
        &self,
        opts: &RemoveOptions,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<RemoveOutcome> {
        poll_cancel(progress, cancel)?;
        remove_paths(self.repo, opts, cancel)
    }

    /// Rename one tracked path in the index and worktree.
    ///
    /// Same as [`Self::move_paths`] with one source.
    ///
    /// # Errors
    ///
    /// Same as [`Self::move_paths`].
    pub fn move_path(
        &self,
        src: &str,
        dst: &str,
        force: bool,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<MoveOutcome> {
        poll_cancel(progress, cancel)?;
        move_path(self.repo, src, dst, force, cancel)
    }

    /// Move tracked sources into `opts.destination`, updating the index once.
    ///
    /// `cancel` is polled before anything changes and while the moves are planned. No
    /// progress phases are reported yet; `progress` is accepted for future use.
    ///
    /// # Errors
    ///
    /// Path validation, move conflicts, index and I/O failures, and
    /// [`crate::error::Error::Cancelled`] when `cancel` fires.
    pub fn move_paths(
        &self,
        opts: &MoveOptions,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<MoveOutcome> {
        poll_cancel(progress, cancel)?;
        move_paths(self.repo, opts, cancel)
    }

    /// Merge conflict style from repository config (`merge.conflictStyle` / `diff3`).
    #[must_use]
    pub fn conflict_style(&self) -> ConflictStyle {
        conflict_style_from_config(self.repo)
    }
}
