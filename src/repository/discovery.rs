use grit_lib::{config::environment::RepositoryOptions, repo::Repository};
use rootcause::{Report, prelude::ResultExt};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub(crate) enum DiscoveryError {
    #[error("repository discovery failed")]
    Open,
    #[error("repository has no working tree")]
    NoWorktree,
    #[error("experimental Grit reads do not support the {0} override")]
    Override(&'static str),
    #[error("repository location changed; reopen gritui")]
    Changed,
}

pub(crate) type DiscoveryResult<T> = Result<T, Report<DiscoveryError>>;

/// The discovery start and the three paths that identify its checkout for this session.
#[derive(Clone, Debug)]
pub(crate) struct SessionTarget {
    anchor: PathBuf,
    git_dir: PathBuf,
    common_git_dir: PathBuf,
    worktree: PathBuf,
}

impl SessionTarget {
    pub(crate) fn discover(path: &Path) -> DiscoveryResult<Self> {
        let options = RepositoryOptions::from_process();
        let anchor = if path.is_absolute() {
            path.to_path_buf()
        } else {
            options.environment.discovery_cwd().join(path)
        };
        let repo = discover(&anchor, &options)?;
        let worktree = repo.work_tree().ok_or(DiscoveryError::NoWorktree)?;
        Ok(Self {
            anchor,
            git_dir: repo.git_dir().to_path_buf(),
            common_git_dir: repo.common_git_dir().to_path_buf(),
            worktree: worktree.to_path_buf(),
        })
    }

    pub(crate) fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    pub(crate) fn common_git_dir(&self) -> &Path {
        &self.common_git_dir
    }

    pub(crate) fn worktree(&self) -> &Path {
        &self.worktree
    }

    pub(super) fn open(&self) -> DiscoveryResult<Repository> {
        self.open_with_options(&RepositoryOptions::from_process())
    }

    pub(super) fn open_with_options(
        &self,
        options: &RepositoryOptions,
    ) -> DiscoveryResult<Repository> {
        // Unlike opening a Git dir with an explicit worktree, discovery checks ownership
        // and resolves worktree configuration anew. The start need not be in that worktree.
        let repo = discover(&self.anchor, options)?;
        if repo.git_dir() != self.git_dir
            || repo.common_git_dir() != self.common_git_dir
            || repo.work_tree() != Some(self.worktree.as_path())
        {
            return Err(Report::<DiscoveryError>::new(DiscoveryError::Changed)
                .attach(format!("discovery path: {}", self.anchor.display()))
                .attach(format!(
                    "expected Git dir {}, common dir {}, worktree {}; found {}, {}, {}",
                    self.git_dir.display(),
                    self.common_git_dir.display(),
                    self.worktree.display(),
                    repo.git_dir().display(),
                    repo.common_git_dir().display(),
                    repo.work_tree()
                        .map_or_else(|| "(none)".into(), |path| path.display().to_string()),
                )));
        }
        Ok(repo)
    }
}

fn target_override(options: &RepositoryOptions) -> Option<&'static str> {
    [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
    ]
    .into_iter()
    .find(|name| std::env::var_os(name).is_some() || options.environment.var_os(name).is_some())
}

fn discover(anchor: &Path, options: &RepositoryOptions) -> DiscoveryResult<Repository> {
    if let Some(name) = target_override(options) {
        return Err(Report::new(DiscoveryError::Override(name)));
    }
    // TODO(grit): Remove after discovery and ownership checks both preserve path identity.
    #[cfg(unix)]
    require_utf8_repository_path(anchor)?;

    // Keep the original spelling so Grit can apply the configured ceiling rules.
    let repo = Repository::discover(Some(anchor), options).context(DiscoveryError::Open)?;

    #[cfg(unix)]
    for resolved in [
        Some(repo.git_dir()),
        Some(repo.common_git_dir()),
        repo.work_tree(),
    ]
    .into_iter()
    .flatten()
    {
        require_utf8_repository_path(resolved)?;
    }
    Ok(repo)
}

#[cfg(unix)]
fn require_utf8_repository_path(path: &Path) -> DiscoveryResult<()> {
    if path.to_str().is_none()
        || path
            .canonicalize()
            .is_ok_and(|canonical| canonical.to_str().is_none())
    {
        let error = std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cannot safely open a repository through a non-UTF-8 path",
        );
        return Err(Report::<std::io::Error>::new(error).context(DiscoveryError::Open));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{git_command, git_stdout, init_repo, stage_and_commit};
    use std::fs;

    #[test]
    fn linked_worktree_open_rejects_a_changed_common_dir() {
        let temp = tempfile::tempdir().expect("fixture directory");
        let main = temp.path().join("main");
        let linked = temp.path().join("linked");
        let other = temp.path().join("other");
        fs::create_dir(&main).unwrap();
        fs::create_dir(&other).unwrap();
        init_repo(&main);
        init_repo(&other);
        fs::write(main.join("tracked"), "contents\n").unwrap();
        stage_and_commit(&main, "tracked", "initial");
        git_stdout(
            git_command(&main)
                .args(["worktree", "add", "-b", "linked"])
                .arg(&linked),
        );

        let target = SessionTarget::discover(&linked).expect("discover from linked checkout");
        assert_ne!(target.git_dir(), target.common_git_dir());
        let repo = target.open().expect("reopen linked checkout");
        assert_eq!(repo.work_tree(), Some(target.worktree()));

        fs::write(
            target.git_dir().join("commondir"),
            format!("{}\n", other.join(".git").display()),
        )
        .unwrap();
        let error = target.open().expect_err("refuse alternate common dir");
        assert!(
            matches!(error.current_context(), DiscoveryError::Changed),
            "{error}"
        );
    }
}
