//! Commit diffs against the first parent.

use super::{diff::DiffOptions, CommitId};
use crate::Result;
use git2::{Diff, Repository};
use std::collections::HashSet;

/// get diff of a commit to its first parent
pub(crate) fn get_commit_diff<'a>(
    repo: &'a Repository,
    id: CommitId,
    pathspec: Option<String>,
    options: Option<DiffOptions>,
    stashes: Option<&HashSet<CommitId>>,
) -> Result<Diff<'a>> {
    let commit = repo.find_commit(id.into())?;
    let commit_tree = commit.tree()?;

    let parent = if commit.parent_count() > 0 {
        repo.find_commit(commit.parent_id(0)?)
            .ok()
            .and_then(|c| c.tree().ok())
    } else {
        None
    };

    let mut opts = git2::DiffOptions::new();
    if let Some(options) = options {
        opts.context_lines(options.context);
        opts.ignore_whitespace(options.ignore_whitespace);
        opts.interhunk_lines(options.interhunk_lines);
    }
    if let Some(p) = &pathspec {
        opts.pathspec(p.clone());
    }
    opts.show_binary(true);

    let mut diff = repo.diff_tree_to_tree(parent.as_ref(), Some(&commit_tree), Some(&mut opts))?;

    if stashes.is_some_and(|stashes| stashes.contains(&id)) {
        if let Ok(untracked_commit) = commit.parent_id(2) {
            let untracked_diff = get_commit_diff(
                repo,
                CommitId::new(untracked_commit),
                pathspec,
                options,
                stashes,
            )?;

            diff.merge(&untracked_diff)?;
        }
    }

    Ok(diff)
}
