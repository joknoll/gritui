use std::path::{Path, PathBuf};

use git2::{Repository, RepositoryOpenFlags};

use crate::error::Result;

#[derive(Clone, Debug)]
pub enum RepoPath {
    Path(PathBuf),
}

impl RepoPath {
    pub fn gitpath(&self) -> &Path {
        match self {
            Self::Path(p) => p.as_path(),
        }
    }
}

impl From<PathBuf> for RepoPath {
    fn from(value: PathBuf) -> Self {
        Self::Path(value)
    }
}

impl From<&str> for RepoPath {
    fn from(p: &str) -> Self {
        Self::Path(PathBuf::from(p))
    }
}

pub fn repo(repo_path: &RepoPath) -> Result<Repository> {
    Ok(Repository::open_ext(
        repo_path.gitpath(),
        RepositoryOpenFlags::FROM_ENV,
        Vec::<&Path>::new(),
    )?)
}

pub fn gix_repo(repo_path: &RepoPath) -> Result<gix::Repository> {
    Ok(gix::ThreadSafeRepository::discover_with_environment_overrides(repo_path.gitpath())?.into())
}
