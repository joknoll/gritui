//! sync git api

//TODO: remove once we have this activated on the toplevel
mod branch;
pub mod commit;
mod commit_details;
mod commit_files;
mod commit_revert;
mod commits_info;
mod config;
pub mod cred;
pub mod diff;
mod hooks;
mod hunks;
mod patches;
pub mod remotes;
mod repository;
mod reset;
pub mod sign;
mod staging;
mod stash;
mod state;
pub(super) mod status;
mod utils;

pub use branch::{
    checkout_branch, delete_branch, get_branch_remote, get_branches_info, rename::rename_branch,
    validate_branch_name,
};
pub use commit::{amend, commit};
pub use commit_details::get_commit_details;
pub use commit_revert::{commit_revert, revert_commit};
pub use commits_info::CommitId;
pub use config::ShowUntrackedFilesConfig;
pub use diff::{get_diff, get_diff_commit};
pub use hooks::{
    hooks_commit_msg_streaming, hooks_post_commit_streaming, hooks_pre_commit_streaming,
    hooks_pre_push_streaming, hooks_prepare_commit_msg_streaming, HookEvent, HookResult,
    PrePushTarget, PrepareCommitMsgSource,
};
pub use hunks::{reset_hunk, stage_hunk, unstage_hunk};
pub use remotes::{get_default_remote_for_fetch, get_default_remote_for_push};
pub use repository::RepoPath;
pub use reset::{reset_repo, reset_stage, reset_workdir};
pub use staging::{discard_lines, stage_lines};
pub use state::{repo_state, RepoState};
pub use status::{get_status, StatusType};
pub use utils::{get_head, get_head_tuple, stage_add_all, stage_add_file, stage_addremoved};

/// test utils
#[cfg(test)]
pub(crate) mod tests {
    use super::{
        commit, stage_add_file,
        status::{get_status, StatusType},
        utils::repo_write_file,
        CommitId, RepoPath,
    };
    use crate::error::Result;
    use git2::Repository;
    use std::{ffi::OsStr, path::Path, process::Command};
    use tempfile::TempDir;

    pub fn repo_init_empty() -> Result<(TempDir, Repository)> {
        init_log();

        sandbox_config_files();

        let td = TempDir::new()?;
        let repo = Repository::init(td.path())?;
        {
            let mut config = repo.config()?;
            config.set_str("user.name", "name")?;
            config.set_str("user.email", "email")?;
        }
        Ok((td, repo))
    }

    pub fn repo_init() -> Result<(TempDir, Repository)> {
        repo_init_with_prefix("gitui")
    }

    #[inline]
    pub fn repo_init_with_prefix(prefix: impl AsRef<OsStr>) -> Result<(TempDir, Repository)> {
        init_log();

        sandbox_config_files();

        let td = TempDir::with_prefix(prefix)?;
        let repo = Repository::init(td.path())?;
        {
            let mut config = repo.config()?;
            config.set_str("user.name", "name")?;
            config.set_str("user.email", "email")?;

            let mut index = repo.index()?;
            let id = index.write_tree()?;

            let tree = repo.find_tree(id)?;
            let sig = repo.signature()?;
            repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])?;
        }
        Ok((td, repo))
    }

    pub fn repo_clone(p: &str) -> Result<(TempDir, Repository)> {
        sandbox_config_files();

        let td = TempDir::new()?;

        let td_path = td.path().as_os_str().to_str().unwrap();

        let repo = Repository::clone(p, td_path).unwrap();

        let mut config = repo.config()?;
        config.set_str("user.name", "name")?;
        config.set_str("user.email", "email")?;

        Ok((td, repo))
    }

    /// write, stage and commit a file
    pub fn write_commit_file(
        repo: &Repository,
        file: &str,
        content: &str,
        commit_name: &str,
    ) -> CommitId {
        repo_write_file(repo, file, content).unwrap();

        stage_add_file(
            &repo.workdir().unwrap().to_str().unwrap().into(),
            Path::new(file),
        )
        .unwrap();

        commit(
            &repo.workdir().unwrap().to_str().unwrap().into(),
            commit_name,
        )
        .unwrap()
    }

    /// helper returning amount of files with changes in the (wd,stage)
    pub fn get_statuses(repo_path: &RepoPath) -> (usize, usize) {
        (
            get_status(repo_path, StatusType::WorkingDir, None)
                .unwrap()
                .len(),
            get_status(repo_path, StatusType::Stage, None)
                .unwrap()
                .len(),
        )
    }

    pub fn debug_cmd_print(path: &RepoPath, cmd: &str) {
        let cmd = debug_cmd(path, cmd);
        eprintln!("\n----\n{cmd}");
    }

    /// Read commit ids in HEAD history.
    pub fn get_commit_ids(repo: &Repository, max_count: usize) -> Vec<CommitId> {
        let mut walk = repo.revwalk().unwrap();
        walk.push_head().unwrap();
        walk.take(max_count).map(|id| id.unwrap().into()).collect()
    }

    /// Same as `repo_init`, but the repo is a bare repo (--bare)
    pub fn repo_init_bare() -> Result<(TempDir, Repository)> {
        init_log();

        sandbox_config_files();

        let tmp_repo_dir = TempDir::new()?;
        let bare_repo = Repository::init_bare(tmp_repo_dir.path())?;
        Ok((tmp_repo_dir, bare_repo))
    }

    /// Calling `set_search_path` with an empty directory makes sure that there
    /// is no git config interfering with our tests (for example user-local
    /// `.gitconfig`).
    pub(crate) fn sandbox_config_files() {
        use git2::{opts::set_search_path, ConfigLevel};
        use std::sync::Once;

        static INIT: Once = Once::new();

        // SAFETY: All test repositories pass through this Once before accessing libgit2 config.
        INIT.call_once(|| unsafe {
            let temp_dir = TempDir::new().unwrap();
            let path = temp_dir.path();

            set_search_path(ConfigLevel::System, path).unwrap();
            set_search_path(ConfigLevel::Global, path).unwrap();
            set_search_path(ConfigLevel::XDG, path).unwrap();
            set_search_path(ConfigLevel::ProgramData, path).unwrap();
        });
    }

    // init log
    fn init_log() {
        let _ = env_logger::builder()
            .is_test(true)
            .filter_level(log::LevelFilter::Trace)
            .try_init();
    }

    fn debug_cmd(path: &RepoPath, cmd: &str) -> String {
        let output = if cfg!(target_os = "windows") {
            Command::new("cmd")
                .args(["/C", cmd])
                .current_dir(path.gitpath())
                .output()
                .unwrap()
        } else {
            Command::new("sh")
                .arg("-c")
                .arg(cmd)
                .current_dir(path.gitpath())
                .output()
                .unwrap()
        };

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        format!(
            "{}{}",
            if stdout.is_empty() {
                String::new()
            } else {
                format!("out:\n{stdout}")
            },
            if stderr.is_empty() {
                String::new()
            } else {
                format!("err:\n{stderr}")
            }
        )
    }
}
