use std::path::Path;

use crate::repository::error::{REWORD_TARGET_CHANGED, fail};
use grit_lib::{
    command_runner::hooks::PostOperationHooks,
    config::ident_resolve::IdentRole,
    objects::ObjectId,
    progress::{CancelToken, NullProgress},
    repo::Repository,
    revwalk::history::{
        ApplyOptions, EmptyPolicy, RefScope, RewordOptions, RewriteOptions, RewritePlan,
    },
    state::HeadState,
};
use rootcause::prelude::ResultExt;

use super::{
    RepositoryError, RepositoryResult, discovery::discover, log::short_commit_id,
    signing::signing_repository,
};

pub(in crate::repository) struct PendingReword {
    repo: Repository,
    commit: ObjectId,
    edit: RewordOptions,
    options: RewriteOptions,
    plan: RewritePlan,
}

impl PendingReword {
    pub(in crate::repository) fn prepare(
        root: &Path,
        id: String,
        message: String,
    ) -> RepositoryResult<(Self, String)> {
        let repo =
            discover(root).context(RepositoryError::Operation("opening reword repository"))?;
        let commit = id
            .parse::<ObjectId>()
            .context(RepositoryError::Operation("reading commit id"))
            .attach_with(|| id.clone())?;
        let committer = repo
            .identity(IdentRole::Committer, repo.identity_now())
            .context(RepositoryError::Operation("resolving reword identity"))?;
        let edit = RewordOptions::default().with_message(message);
        let options = RewriteOptions::new(committer)
            .with_scope(RefScope::Head)
            .with_empty(EmptyPolicy::Keep)
            .with_sign(false);
        let history = repo.history();
        let plan = history
            .reword(commit, &edit, &options)
            .context(RepositoryError::Operation("planning history reword"))
            .attach_with(|| id.clone())?;
        let [update] = plan.ref_updates.as_slice() else {
            return Err(fail("no HEAD ref to rewrite").attach(id));
        };
        if plan.head.old_tree != plan.head.new_tree {
            return Err(fail("reword would change the HEAD tree").attach(id));
        }
        history
            .verify_plan(&plan)
            .context(RepositoryError::Operation("checking history reword"))
            .attach_with(|| id.clone())?;
        let affected = plan.commits.len();
        let name = update.name.as_str();
        let old = update.old.to_string();
        let prompt = format!(
            "Reword {} (rewrites {affected} commits)?\n{}  {name}",
            short_commit_id(&id),
            short_commit_id(&old)
        );
        Ok((
            Self {
                repo,
                commit,
                edit,
                options,
                plan,
            },
            prompt,
        ))
    }

    pub(in crate::repository) fn apply(mut self) -> RepositoryResult<String> {
        let id = self.commit.to_string();
        self.check_targets().attach_with(|| id.clone())?;
        self.repo
            .reload_config()
            .context(RepositoryError::Operation("reloading reword configuration"))?;
        let config = self
            .repo
            .config()
            .snapshot()
            .context(RepositoryError::Operation("reading reword configuration"))?;
        let sign = config
            .get_bool("commit.gpgsign")
            .context(RepositoryError::Operation("reading reword signing policy"))?
            .unwrap_or(false);
        let history = self.repo.history();
        if sign {
            // The pinned engine signs while planning, not during apply. Keep preview
            // unsigned and accept a signed replacement only for the same approved edit.
            self.options.sign = true;
            let signing_repo = signing_repository(&self.repo, &config)?;
            let signed = signing_repo
                .as_ref()
                .unwrap_or(&self.repo)
                .history()
                .reword(self.commit, &self.edit, &self.options)
                .context(RepositoryError::Operation("signing reworded commits"))
                .attach_with(|| id.clone())?;
            if !same_rewrite(&self.plan, &signed) {
                return Err(fail(REWORD_TARGET_CHANGED).attach(id));
            }
            self.plan = signed;
            self.check_targets().attach_with(|| id.clone())?;
        }
        // The existing `git history reword` operation did not run these hooks.
        let apply = ApplyOptions::new(self.options.committer, format!("reword: updating {id}"))
            .with_hooks(PostOperationHooks::Skip);
        history
            .apply(&self.plan, &apply, &mut NullProgress, &CancelToken::never())
            .context(RepositoryError::Operation("applying history reword"))
            .attach_with(|| id.clone())?;
        Ok(id)
    }

    fn check_targets(&self) -> RepositoryResult<()> {
        let refs = self.repo.references();
        let head = refs
            .head()
            .context(RepositoryError::Operation("reading reword HEAD"))?;
        let reference = match &head {
            HeadState::Branch { refname, .. } => Some(refname.as_str()),
            HeadState::Detached { .. } | HeadState::Invalid => None,
        };
        if head.oid().copied() != self.plan.head.old_commit
            || reference != self.plan.head.head_ref.as_deref()
        {
            return Err(fail(REWORD_TARGET_CHANGED));
        }
        for update in &self.plan.ref_updates {
            let name = update.name.as_str();
            let live = refs
                .resolve(&update.name)
                .context(RepositoryError::Operation("checking reword ref"))
                .attach_with(|| name.to_owned())?;
            if live != update.old {
                return Err(fail(REWORD_TARGET_CHANGED).attach(name.to_owned()));
            }
            if let Some(branch) = name.strip_prefix("refs/heads/") {
                self.repo
                    .worktrees()
                    .ensure_branch_not_checked_out_elsewhere(branch)
                    .context(RepositoryError::Operation("checking reword worktrees"))
                    .attach_with(|| name.to_owned())?;
            }
        }
        Ok(())
    }
}

fn same_rewrite(unsigned: &RewritePlan, signed: &RewritePlan) -> bool {
    unsigned.head == signed.head
        && unsigned
            .ref_updates
            .iter()
            .map(|u| (&u.name, u.old))
            .eq(signed.ref_updates.iter().map(|u| (&u.name, u.old)))
        && unsigned
            .commits
            .iter()
            .map(|c| (c.old, &c.subject, c.new.is_some(), c.reused))
            .eq(signed
                .commits
                .iter()
                .map(|c| (c.old, &c.subject, c.new.is_some(), c.reused)))
}
