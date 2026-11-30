use asyncgit::sync::RepoPath;
use grit_lib::{
    command_runner::hooks::PostOperationHooks,
    config::{
        ConfigSet,
        environment::{ConfigOverride, RepositoryOptions},
        ident_resolve::IdentRole,
    },
    objects::ObjectId,
    progress::{CancelToken, NullProgress},
    repo::Repository,
    revwalk::history::{
        ApplyOptions, EmptyPolicy, RefScope, RewordOptions, RewriteOptions, RewritePlan,
    },
    state::HeadState,
};
use rootcause::{Report, prelude::ResultExt};

use super::{RepositoryError, RepositoryResult, discover};

pub(in crate::repository) struct PendingReword {
    repo: Repository,
    commit: ObjectId,
    edit: RewordOptions,
    options: RewriteOptions,
    plan: RewritePlan,
}

impl PendingReword {
    pub(in crate::repository) fn prepare(
        root: &RepoPath,
        id: String,
        message: String,
    ) -> RepositoryResult<(Self, String)> {
        let repo = discover(root.gitpath())
            .context(RepositoryError::Operation("opening reword repository"))?;
        let commit = id
            .parse::<ObjectId>()
            .context(RepositoryError::Operation("reading commit id"))
            .attach_with(|| id.clone())?;
        let committer = repo
            .identity(IdentRole::Committer, repo.identity_now())
            .context(RepositoryError::Operation("resolving reword identity"))?;
        let edit = RewordOptions::default().with_message(message);
        let options = RewriteOptions {
            scope: RefScope::Head,
            empty: EmptyPolicy::Keep,
            committer,
            preserve_committer: false,
            sign: false,
        };
        let history = repo.history();
        let plan = history
            .reword(commit, &edit, &options)
            .context(RepositoryError::Operation("planning history reword"))
            .attach_with(|| id.clone())?;
        let [update] = plan.ref_updates.as_slice() else {
            return Err(Report::<RepositoryError>::new(RepositoryError::Operation(
                "no HEAD ref to rewrite",
            ))
            .attach(id));
        };
        if plan.head.old_tree != plan.head.new_tree {
            return Err(Report::<RepositoryError>::new(RepositoryError::Operation(
                "reword would change the HEAD tree",
            ))
            .attach(id));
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
            &id[..8],
            &old[..8]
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
                return Err(
                    Report::<RepositoryError>::new(RepositoryError::RewordTargetChanged).attach(id),
                );
            }
            self.plan = signed;
            self.check_targets().attach_with(|| id.clone())?;
        }
        let apply = ApplyOptions {
            identity: self.options.committer,
            reflog_message: format!("reword: updating {id}"),
            record_operation: None,
            // The existing `git history reword` operation did not run these hooks.
            hooks: PostOperationHooks::Skip,
        };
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
            _ => None,
        };
        if head.oid().copied() != self.plan.head.old_commit
            || reference != self.plan.head.head_ref.as_deref()
        {
            return Err(Report::new(RepositoryError::RewordTargetChanged));
        }
        for update in &self.plan.ref_updates {
            let name = update.name.as_str();
            let live = refs
                .resolve(name)
                .context(RepositoryError::Operation("checking reword ref"))
                .attach_with(|| name.to_owned())?;
            if live != update.old {
                return Err(
                    Report::<RepositoryError>::new(RepositoryError::RewordTargetChanged)
                        .attach(name.to_owned()),
                );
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

// Grit 0.5.33 expands SSH key paths using an empty environment. Resolve the
// same configured key in a signing-only handle without changing Git config.
fn signing_repository(
    repo: &Repository,
    config: &ConfigSet,
) -> RepositoryResult<Option<Repository>> {
    let format = config
        .get("gpg.format")
        .context(RepositoryError::Operation("reading signing format"))?;
    if format.as_deref() != Some("ssh") {
        return Ok(None);
    }
    let Some(key) = config
        .get("user.signingkey")
        .context(RepositoryError::Operation("reading SSH signing key"))?
    else {
        return Ok(None);
    };
    let Some(relative) = key.strip_prefix("~/") else {
        return Ok(None);
    };
    let mut environment = repo.environment().clone();
    let Some(home) = environment.var_os("HOME") else {
        return Ok(None);
    };
    let path = std::path::PathBuf::from(home).join(relative.trim_start_matches('/'));
    let resolved = path.into_os_string().into_string().map_err(|_| {
        Report::new(RepositoryError::Operation(
            "SSH signing key path is not UTF-8",
        ))
    })?;
    let setting = ConfigOverride::new("user.signingkey", Some(resolved))
        .context(RepositoryError::Operation("resolving SSH signing key"))?;
    environment.push_config_override(&setting);
    let root = repo
        .work_tree()
        .ok_or_else(|| Report::new(RepositoryError::Operation("reword requires a worktree")))?;
    let options = RepositoryOptions::with_environment(environment);
    let signing = Repository::discover(Some(root), &options).context(
        RepositoryError::Operation("opening reword signing repository"),
    )?;
    Ok(Some(signing))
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
