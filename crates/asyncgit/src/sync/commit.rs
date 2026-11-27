//! Git Api for Commits
use super::{CommitId, RepoPath};
use crate::sync::sign::{create_signed_commit, SignBuilder};
use crate::{
    error::{Error, Result},
    sync::{repository::repo, utils::get_head_repo},
};
use git2::{message_prettify, ErrorCode, Repository, Signature};

pub fn amend(repo_path: &RepoPath, id: CommitId, msg: &str) -> Result<CommitId> {
    let repo = repo(repo_path)?;
    let config = repo.config()?;

    let commit = repo.find_commit(id.into())?;

    let mut index = repo.index()?;
    let tree_id = index.write_tree()?;
    let tree = repo.find_tree(tree_id)?;

    let committer = signature_allow_undefined_name(&repo)?;
    if config.get_bool("commit.gpgsign").unwrap_or(false) {
        let head = repo.head()?;
        if head.target() != Some(commit.id()) {
            return Err(Error::SignAmendNonLastCommit);
        }

        let name = super::utils::bytes2string(head.name_bytes())?;
        let signer = SignBuilder::from_gitconfig(&repo, &config)?;
        let parents = commit.parents().collect::<Vec<_>>();
        let parents = parents.iter().collect::<Vec<_>>();
        let new_id = create_signed_commit(
            &repo,
            signer.as_ref(),
            &commit.author(),
            &committer,
            msg,
            &tree,
            &parents,
        )?;
        // Advance the ref only after signing, and only if its tip did not change.
        repo.reference_matching(&name, new_id, true, commit.id(), msg)?;
        return Ok(new_id.into());
    }

    let new_id = commit.amend(
        Some("HEAD"),
        None,
        Some(&committer), // Passing a value will overwrite the committer.
        None,
        Some(msg),
        Some(&tree),
    )?;

    Ok(CommitId::new(new_id))
}

/// Wrap `Repository::signature` to allow unknown user.name.
///
/// See <https://github.com/gitui-org/gitui/issues/79>.
pub(crate) fn signature_allow_undefined_name(
    repo: &Repository,
) -> std::result::Result<Signature<'_>, git2::Error> {
    let signature = repo.signature();

    if let Err(ref e) = signature {
        if e.code() == ErrorCode::NotFound {
            let config = repo.config()?;

            if let (Err(_), Ok(email_entry)) = (
                config.get_entry("user.name"),
                config.get_entry("user.email"),
            ) {
                if let Ok(email) = email_entry.value() {
                    return Signature::now("unknown", email);
                }
            };
        }
    }

    signature
}

/// Create a commit without running hooks. Hook runners are separate.
pub fn commit(repo_path: &RepoPath, msg: &str) -> Result<CommitId> {
    let repo = repo(repo_path)?;
    let config = repo.config()?;
    let signature = signature_allow_undefined_name(&repo)?;
    let mut index = repo.index()?;
    let tree_id = index.write_tree()?;
    let tree = repo.find_tree(tree_id)?;

    let parents = if let Ok(id) = get_head_repo(&repo) {
        vec![repo.find_commit(id.into())?]
    } else {
        Vec::new()
    };

    let parents = parents.iter().collect::<Vec<_>>();

    let commit_id = if config.get_bool("commit.gpgsign").unwrap_or(false) {
        let signer = SignBuilder::from_gitconfig(&repo, &config)?;
        let commit_id = create_signed_commit(
            &repo,
            signer.as_ref(),
            &signature,
            &signature,
            msg,
            &tree,
            parents.as_slice(),
        )?;

        // manually advance to the new commit ID
        // repo.commit does that on its own, repo.commit_signed does not
        // if there is no head, read default branch or default to "master"
        if let Ok(mut head) = repo.head() {
            head.set_target(commit_id, msg)?;
        } else {
            let default_branch_name = config.get_str("init.defaultBranch").unwrap_or("master");
            repo.reference(
                &format!("refs/heads/{default_branch_name}"),
                commit_id,
                true,
                msg,
            )?;
        }

        commit_id
    } else {
        repo.commit(
            Some("HEAD"),
            &signature,
            &signature,
            msg,
            &tree,
            parents.as_slice(),
        )?
    };

    Ok(commit_id.into())
}

/// Loads the comment prefix from config & uses it to prettify commit messages
pub fn commit_message_prettify(repo_path: &RepoPath, message: String) -> Result<String> {
    let comment_char = repo(repo_path)?
        .config()?
        .get_string("core.commentChar")
        .ok()
        .and_then(|char_string| char_string.chars().next())
        .unwrap_or('#') as u8;

    Ok(message_prettify(message, Some(comment_char))?)
}

#[cfg(test)]
mod tests {
    use crate::error::Error;
    use crate::error::Result;
    use crate::sync::{
        commit, get_commit_details, stage_add_file,
        tests::{get_statuses, repo_init, repo_init_empty},
        utils::get_head,
        RepoPath,
    };
    use commit::{amend, commit_message_prettify};
    use git2::Repository;
    use std::{fs::File, io::Write, path::Path};

    fn count_commits(repo: &Repository) -> usize {
        let mut walk = repo.revwalk().unwrap();
        walk.push_head().unwrap();
        let commits: std::result::Result<Vec<_>, _> = walk.collect();
        commits.unwrap().len()
    }

    #[test]
    fn test_commit() {
        let file_path = Path::new("foo");
        let (_td, repo) = repo_init().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        File::create(root.join(file_path))
            .unwrap()
            .write_all(b"test\nfoo")
            .unwrap();

        assert_eq!(get_statuses(repo_path), (1, 0));

        stage_add_file(repo_path, file_path).unwrap();

        assert_eq!(get_statuses(repo_path), (0, 1));

        commit(repo_path, "commit msg").unwrap();

        assert_eq!(get_statuses(repo_path), (0, 0));
    }

    #[test]
    fn test_commit_in_empty_repo() {
        let file_path = Path::new("foo");
        let (_td, repo) = repo_init_empty().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        assert_eq!(get_statuses(repo_path), (0, 0));

        File::create(root.join(file_path))
            .unwrap()
            .write_all(b"test\nfoo")
            .unwrap();

        assert_eq!(get_statuses(repo_path), (1, 0));

        stage_add_file(repo_path, file_path).unwrap();

        assert_eq!(get_statuses(repo_path), (0, 1));

        commit(repo_path, "commit msg").unwrap();

        assert_eq!(get_statuses(repo_path), (0, 0));
    }

    #[test]
    fn test_amend() -> Result<()> {
        let file_path1 = Path::new("foo");
        let file_path2 = Path::new("foo2");
        let (_td, repo) = repo_init_empty()?;
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        File::create(root.join(file_path1))?.write_all(b"test1")?;

        stage_add_file(repo_path, file_path1)?;
        let id = commit(repo_path, "commit msg")?;

        assert_eq!(count_commits(&repo), 1);

        File::create(root.join(file_path2))?.write_all(b"test2")?;

        stage_add_file(repo_path, file_path2)?;

        let new_id = amend(repo_path, id, "amended")?;

        assert_eq!(count_commits(&repo), 1);

        let details = get_commit_details(repo_path, new_id)?;
        assert_eq!(details.message.unwrap().subject, "amended");

        let tree = repo.find_commit(new_id.into())?.tree()?;
        assert_eq!(tree.len(), 2);

        let head = get_head(repo_path)?;

        assert_eq!(head, new_id);

        Ok(())
    }

    #[test]
    fn failed_signed_amend_leaves_head_and_staged_changes_intact() -> Result<()> {
        let (root, repo) = repo_init()?;
        let repo_path = RepoPath::Path(root.path().to_path_buf());
        let head = commit(&repo_path, "before amend")?;
        let file = Path::new("staged");
        std::fs::write(root.path().join(file), "staged content")?;
        stage_add_file(&repo_path, file)?;

        let mut config = repo.config()?;
        config.set_bool("commit.gpgsign", true)?;
        config.set_str("gpg.format", "invalid")?;

        assert!(matches!(
            amend(&repo_path, head, "amended"),
            Err(Error::SignBuilder(_))
        ));
        assert_eq!(get_head(&repo_path)?, head);
        assert_eq!(get_statuses(&repo_path), (0, 1));
        Ok(())
    }

    #[test]
    fn test_amend_with_different_user() {
        let file_path1 = Path::new("foo");
        let file_path2 = Path::new("foo2");
        let (_td, repo) = repo_init_empty().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        File::create(root.join(file_path1))
            .unwrap()
            .write_all(b"test1")
            .unwrap();

        stage_add_file(repo_path, file_path1).unwrap();
        let id = commit(repo_path, "commit msg").unwrap();

        let amended_details = get_commit_details(repo_path, id).unwrap();

        assert_eq!(amended_details.committer, None);

        File::create(root.join(file_path2))
            .unwrap()
            .write_all(b"test2")
            .unwrap();

        stage_add_file(repo_path, file_path2).unwrap();

        repo.config()
            .unwrap()
            .set_str("user.name", "changed name")
            .unwrap();
        repo.config()
            .unwrap()
            .set_str("user.email", "changed@example.com")
            .unwrap();

        let new_id = amend(repo_path, id, "amended").unwrap();

        let amended_details = get_commit_details(repo_path, new_id).unwrap();
        assert_eq!(amended_details.author.name, "name");
        assert_eq!(amended_details.author.email, "email");
        let committer = amended_details.committer.unwrap();
        assert_eq!(committer.name, "changed name");
        assert_eq!(committer.email, "changed@example.com");
    }

    /// Beware: this test has to be run with a `$HOME/.gitconfig` that has
    /// `user.email` not set. Otherwise, git falls back to the value of
    /// `user.email` in `$HOME/.gitconfig` and this test fails.
    ///
    /// As of February 2021, `repo_init_empty` sets all git config locations
    /// to an empty temporary directory, so this constraint is met.
    #[test]
    fn test_empty_email() -> Result<()> {
        let file_path = Path::new("foo");
        let (_td, repo) = repo_init_empty().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        File::create(root.join(file_path))?.write_all(b"test\nfoo")?;

        stage_add_file(repo_path, file_path)?;

        repo.config()?.remove("user.email")?;

        let error = commit(repo_path, "commit msg");

        assert!(error.is_err());

        repo.config()?.set_str("user.email", "email")?;

        let success = commit(repo_path, "commit msg");

        assert!(success.is_ok());
        assert_eq!(count_commits(&repo), 1);

        let details = get_commit_details(repo_path, success.unwrap()).unwrap();

        assert_eq!(details.author.name, "name");
        assert_eq!(details.author.email, "email");

        Ok(())
    }

    /// See comment to `test_empty_email`.
    #[test]
    fn test_empty_name() -> Result<()> {
        let file_path = Path::new("foo");
        let (_td, repo) = repo_init_empty().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        File::create(root.join(file_path))?.write_all(b"test\nfoo")?;

        stage_add_file(repo_path, file_path)?;

        repo.config()?.remove("user.name")?;

        let mut success = commit(repo_path, "commit msg");

        assert!(success.is_ok());
        assert_eq!(count_commits(&repo), 1);

        let mut details = get_commit_details(repo_path, success.unwrap()).unwrap();

        assert_eq!(details.author.name, "unknown");
        assert_eq!(details.author.email, "email");

        repo.config()?.set_str("user.name", "name")?;

        success = commit(repo_path, "commit msg");

        assert!(success.is_ok());
        assert_eq!(count_commits(&repo), 2);

        details = get_commit_details(repo_path, success.unwrap()).unwrap();

        assert_eq!(details.author.name, "name");
        assert_eq!(details.author.email, "email");

        Ok(())
    }

    #[test]
    fn test_empty_comment_char() -> Result<()> {
        let (_td, repo) = repo_init_empty().unwrap();

        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        let message =
            commit_message_prettify(repo_path, "#This is a test message\nTest".to_owned())?;

        assert_eq!(message, "Test\n");
        Ok(())
    }

    #[test]
    fn test_with_comment_char() -> Result<()> {
        let (_td, repo) = repo_init_empty().unwrap();

        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        repo.config()?.set_str("core.commentChar", ";")?;

        let message =
            commit_message_prettify(repo_path, ";This is a test message\nTest".to_owned())?;

        assert_eq!(message, "Test\n");

        Ok(())
    }
}
