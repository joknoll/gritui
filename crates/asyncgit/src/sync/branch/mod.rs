//! branch functions

pub(super) mod rename;

use super::{utils::bytes2string, RepoPath};
#[cfg(test)]
use crate::sync::utils::get_head_repo;
use crate::{
    error::{Error, Result},
    sync::{remotes::get_default_remote_for_push_in_repo, repository::repo, CommitId},
};
use git2::{Branch, BranchType, Repository};

#[derive(Clone, Debug)]
pub struct LocalBranch {
    pub is_head: bool,

    pub upstream: Option<UpstreamBranch>,
}

#[derive(Clone, Debug)]
pub struct UpstreamBranch {
    pub reference: String,
}

#[derive(Clone, Debug)]
enum BranchDetails {
    Local(LocalBranch),
    Remote,
}

#[derive(Clone, Debug)]
pub struct BranchInfo {
    pub name: String,

    pub reference: String,

    pub top_commit_message: String,

    pub top_commit: CommitId,
    details: BranchDetails,
}

impl BranchInfo {
    /// returns details about local branch or None
    pub const fn local_details(&self) -> Option<&LocalBranch> {
        if let BranchDetails::Local(details) = &self.details {
            return Some(details);
        }

        None
    }
}

pub fn validate_branch_name(name: &str) -> Result<bool> {
    let valid = Branch::name_is_valid(name)?;

    Ok(valid)
}

/// returns a list of `BranchInfo` with a simple summary on each branch
/// `local` filters for local branches otherwise remote branches will be returned
pub fn get_branches_info(repo_path: &RepoPath, local: bool) -> Result<Vec<BranchInfo>> {
    let repo = repo(repo_path)?;

    let filter = if local {
        BranchType::Local
    } else {
        BranchType::Remote
    };

    let mut branches_for_display: Vec<BranchInfo> = repo
        .branches(Some(filter))?
        .map(|b| {
            let branch = b?.0;
            let top_commit = branch.get().peel_to_commit()?;
            let reference = bytes2string(branch.get().name_bytes())?;
            let upstream = branch.upstream();

            let name_bytes = branch.name_bytes()?;

            let upstream_branch = upstream.ok().and_then(|upstream| {
                bytes2string(upstream.get().name_bytes())
                    .ok()
                    .map(|reference| UpstreamBranch { reference })
            });

            let details = if local {
                BranchDetails::Local(LocalBranch {
                    is_head: branch.is_head(),
                    upstream: upstream_branch,
                })
            } else {
                BranchDetails::Remote
            };

            Ok(BranchInfo {
                name: bytes2string(name_bytes)?,
                reference,
                top_commit_message: bytes2string(top_commit.summary_bytes().unwrap_or_default())?,
                top_commit: top_commit.id().into(),
                details,
            })
        })
        .filter_map(Result::ok)
        .collect();

    branches_for_display.sort_by(|a, b| a.name.cmp(&b.name));

    Ok(branches_for_display)
}

pub(crate) fn branch_set_upstream_after_push(repo: &Repository, branch_name: &str) -> Result<()> {
    let mut branch = repo.find_branch(branch_name, BranchType::Local)?;

    if branch.upstream().is_err() {
        let remote = get_default_remote_for_push_in_repo(repo)?;
        let upstream_name = format!("{remote}/{branch_name}");
        branch.set_upstream(Some(upstream_name.as_str()))?;
    }

    Ok(())
}

/// returns remote of the upstream tracking branch for `branch`
pub fn get_branch_remote(repo_path: &RepoPath, branch: &str) -> Result<Option<String>> {
    let repo = repo(repo_path)?;
    let branch = repo.find_branch(branch, BranchType::Local)?;
    let reference = bytes2string(branch.get().name_bytes())?;
    let remote_name = repo.branch_upstream_remote(&reference).ok();
    if let Some(remote_name) = remote_name {
        Ok(Some(bytes2string(remote_name.as_ref())?))
    } else {
        Ok(None)
    }
}

/// Retrieve the upstream merge of a local `branch`,
/// configured in "branch.*.merge"
///
/// For details check git2 `branch_upstream_merge`
pub fn get_branch_upstream_merge(repo_path: &RepoPath, branch: &str) -> Result<Option<String>> {
    let repo = repo(repo_path)?;
    let branch = repo.find_branch(branch, BranchType::Local)?;
    let reference = bytes2string(branch.get().name_bytes())?;
    let remote_name = repo.branch_upstream_merge(&reference).ok();
    if let Some(remote_name) = remote_name {
        Ok(Some(bytes2string(remote_name.as_ref())?))
    } else {
        Ok(None)
    }
}

/// Switch branch to given `branch_name`.
///
/// Method will fail if there are conflicting changes between current and target branch. However,
/// if files are not conflicting, they will remain in tree (e.g. tracked new file is not
/// conflicting and therefore is kept in tree even after checkout).
pub fn checkout_branch(repo_path: &RepoPath, branch_name: &str) -> Result<()> {
    let repo = repo(repo_path)?;

    let branch = repo.find_branch(branch_name, BranchType::Local)?;

    let branch_ref = branch.into_reference();

    let target_treeish = branch_ref.peel_to_tree()?;
    let target_treeish_object = target_treeish.as_object();

    // modify state to match branch's state
    repo.checkout_tree(
        target_treeish_object,
        Some(&mut git2::build::CheckoutBuilder::new()),
    )?;

    let branch_ref = branch_ref
        .name()
        .map_err(|_| Error::Generic(String::from("branch ref not found")));

    // modify HEAD to point to given branch
    repo.set_head(branch_ref?)?;

    Ok(())
}

/// The user must not be on the branch for the branch to be deleted
pub fn delete_branch(repo_path: &RepoPath, branch_ref: &str) -> Result<()> {
    let repo = repo(repo_path)?;
    let branch_as_ref = repo.find_reference(branch_ref)?;
    let mut branch = git2::Branch::wrap(branch_as_ref);
    if branch.is_head() {
        return Err(Error::Generic("You cannot be on the branch you want to delete, switch branch, then delete this branch".to_string()));
    }
    branch.delete()?;
    Ok(())
}

/// Test fixture: create a branch at HEAD and switch to it.
#[cfg(test)]
pub(super) fn create_branch(repo_path: &RepoPath, name: &str) -> Result<String> {
    let repo = repo(repo_path)?;

    let head_id = get_head_repo(&repo)?;
    let head_commit = repo.find_commit(head_id.into())?;

    let branch = repo.branch(name, &head_commit, false)?;
    let branch_ref = branch.into_reference();
    let branch_ref_name = bytes2string(branch_ref.name_bytes())?;
    repo.set_head(branch_ref_name.as_str())?;

    Ok(branch_ref_name)
}

#[cfg(test)]
mod tests_branches {
    use super::*;
    use crate::sync::{
        remotes::{get_remotes, push::push_branch},
        rename_branch,
        tests::{debug_cmd_print, repo_clone, repo_init, repo_init_bare, write_commit_file},
    };

    #[test]
    fn test_smoke() {
        let (_td, repo) = repo_init().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        assert_eq!(
            get_branches_info(repo_path, true)
                .unwrap()
                .iter()
                .map(|b| b.name.clone())
                .collect::<Vec<_>>(),
            vec!["master"]
        );
    }

    #[test]
    fn test_multiple() {
        let (_td, repo) = repo_init().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        create_branch(repo_path, "test").unwrap();

        assert_eq!(
            get_branches_info(repo_path, true)
                .unwrap()
                .iter()
                .map(|b| b.name.clone())
                .collect::<Vec<_>>(),
            vec!["master", "test"]
        );
    }

    fn clone_branch_commit_push(target: &str, branch_name: &str) {
        let (dir, repo) = repo_clone(target).unwrap();
        let dir = dir.path().to_str().unwrap();

        write_commit_file(&repo, "f1.txt", "foo", "c1");
        rename_branch(&dir.into(), "refs/heads/master", branch_name).unwrap();
        push_branch(&dir.into(), "origin", branch_name, false, false, None, None).unwrap();
    }

    #[test]
    fn test_remotes_of_branches() {
        let (r1_path, _remote1) = repo_init_bare().unwrap();
        let (r2_path, _remote2) = repo_init_bare().unwrap();
        let (_r, repo) = repo_init().unwrap();

        let r1_path = r1_path.path().to_str().unwrap();
        let r2_path = r2_path.path().to_str().unwrap();

        //Note: create those test branches in our remotes
        clone_branch_commit_push(r1_path, "r1branch");
        clone_branch_commit_push(r2_path, "r2branch");

        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        //add the remotes
        repo.remote("r1", r1_path).unwrap();
        repo.remote("r2", r2_path).unwrap();

        //verify we got the remotes
        let remotes = get_remotes(repo_path).unwrap();
        assert_eq!(remotes, vec![String::from("r1"), String::from("r2")]);

        //verify we got only master right now
        let branches = get_branches_info(repo_path, true).unwrap();
        assert_eq!(branches.len(), 1);
        assert_eq!(branches[0].name, String::from("master"));

        //pull stuff from the two remotes
        debug_cmd_print(repo_path, "git pull r1");
        debug_cmd_print(repo_path, "git pull r2");

        //create local tracking branches
        debug_cmd_print(repo_path, "git checkout --track r1/r1branch");
        debug_cmd_print(repo_path, "git checkout --track r2/r2branch");

        let branches = get_branches_info(repo_path, true).unwrap();
        assert_eq!(branches.len(), 3);

        assert_eq!(
            get_branch_remote(repo_path, "r1branch").unwrap().unwrap(),
            String::from("r1")
        );

        assert_eq!(
            get_branch_remote(repo_path, "r2branch").unwrap().unwrap(),
            String::from("r2")
        );
    }

    #[test]
    fn test_branch_remote_no_upstream() {
        let (_r, repo) = repo_init().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        assert_eq!(get_branch_remote(repo_path, "master").unwrap(), None);
    }

    #[test]
    fn test_branch_remote_no_branch() {
        let (_r, repo) = repo_init().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        assert!(get_branch_remote(repo_path, "foo").is_err());
    }

    #[test]
    fn test_branch_no_upstream_merge_config() {
        let (_r, repo) = repo_init().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        let upstream_merge_res = get_branch_upstream_merge(repo_path, "master");
        assert!(upstream_merge_res.is_ok_and(|v| v.as_ref().is_none()));
    }

    #[test]
    fn test_branch_with_upstream_merge_config() {
        let (_r, repo) = repo_init().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        let branch_name = "master";
        let upstream_merge = "refs/heads/master";

        let mut config = repo.config().unwrap();
        config
            .set_str(&format!("branch.{branch_name}.merge"), upstream_merge)
            .expect("fail set branch merge config");

        let upstream_merge_res = get_branch_upstream_merge(repo_path, branch_name);
        assert!(upstream_merge_res
            .as_ref()
            .is_ok_and(|v| v.as_ref().is_some()));
        assert_eq!(&upstream_merge_res.unwrap().unwrap(), upstream_merge);
    }
}

#[cfg(test)]
mod tests_checkout {
    use super::*;
    use crate::sync::{stage_add_file, tests::repo_init};
    use std::{fs::File, path::Path};

    #[test]
    fn test_smoke() {
        let (_td, repo) = repo_init().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        assert!(checkout_branch(repo_path, "master").is_ok());
        assert!(checkout_branch(repo_path, "foobar").is_err());
    }

    #[test]
    fn test_multiple() {
        let (_td, repo) = repo_init().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        create_branch(repo_path, "test").unwrap();

        assert!(checkout_branch(repo_path, "test").is_ok());
        assert!(checkout_branch(repo_path, "master").is_ok());
        assert!(checkout_branch(repo_path, "test").is_ok());
    }

    #[test]
    fn test_branch_with_slash_in_name() {
        let (_td, repo) = repo_init().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        create_branch(repo_path, "foo/bar").unwrap();
        checkout_branch(repo_path, "foo/bar").unwrap();
    }

    #[test]
    fn test_staged_new_file() {
        let (_td, repo) = repo_init().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        create_branch(repo_path, "test").unwrap();

        let filename = "file.txt";
        let file = root.join(filename);
        File::create(&file).unwrap();

        stage_add_file(repo_path, Path::new(filename)).unwrap();

        assert!(checkout_branch(repo_path, "test").is_ok());
    }
}

#[cfg(test)]
mod test_delete_branch {
    use super::*;
    use crate::sync::tests::repo_init;

    #[test]
    fn test_delete_branch() {
        let (_td, repo) = repo_init().unwrap();
        let root = repo.path().parent().unwrap();
        let repo_path: &RepoPath = &root.as_os_str().to_str().unwrap().into();

        create_branch(repo_path, "branch1").unwrap();
        create_branch(repo_path, "branch2").unwrap();

        checkout_branch(repo_path, "branch1").unwrap();

        assert_eq!(
            repo.branches(None)
                .unwrap()
                .nth(1)
                .unwrap()
                .unwrap()
                .0
                .name()
                .unwrap()
                .unwrap(),
            "branch2"
        );

        delete_branch(repo_path, "refs/heads/branch2").unwrap();

        assert_eq!(
            repo.branches(None)
                .unwrap()
                .nth(1)
                .unwrap()
                .unwrap()
                .0
                .name()
                .unwrap()
                .unwrap(),
            "master"
        );
    }
}

#[cfg(test)]
mod test_remote_branches {
    use super::*;
    use crate::sync::remotes::push::push_branch;
    use crate::sync::tests::{repo_clone, repo_init_bare, write_commit_file};

    #[test]
    fn test_remote_branches() {
        let (r1_dir, _repo) = repo_init_bare().unwrap();

        let (clone1_dir, clone1) = repo_clone(r1_dir.path().to_str().unwrap()).unwrap();

        let clone1_dir = clone1_dir.path().to_str().unwrap();

        // clone1

        write_commit_file(&clone1, "test.txt", "test", "commit1");

        push_branch(
            &clone1_dir.into(),
            "origin",
            "master",
            false,
            false,
            None,
            None,
        )
        .unwrap();

        create_branch(&clone1_dir.into(), "foo").unwrap();

        write_commit_file(&clone1, "test.txt", "test2", "commit2");

        push_branch(
            &clone1_dir.into(),
            "origin",
            "foo",
            false,
            false,
            None,
            None,
        )
        .unwrap();

        // clone2

        let (clone2_dir, _clone2) = repo_clone(r1_dir.path().to_str().unwrap()).unwrap();

        let clone2_dir = clone2_dir.path().to_str().unwrap();

        let local_branches = get_branches_info(&clone2_dir.into(), true).unwrap();

        assert_eq!(local_branches.len(), 1);

        let branches = get_branches_info(&clone2_dir.into(), false).unwrap();
        assert_eq!(branches.len(), 3);
        assert_eq!(&branches[0].name, "origin/HEAD");
        assert_eq!(&branches[1].name, "origin/foo");
        assert_eq!(&branches[2].name, "origin/master");
    }
}
