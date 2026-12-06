use grit_lib::error::Error as GritError;
use rootcause::Report;
use std::path::Path;

use grit_lib::{config::environment::RepositoryOptions, repo::Repository};
#[cfg(unix)]
use std::borrow::Cow;

pub(crate) fn target_override() -> Option<&'static str> {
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
    .find(|name| std::env::var_os(name).is_some())
}

/// Discovery fails with Grit's own error; callers add what they were opening it for.
pub(crate) type DiscoveryResult<T> = Result<T, Report<GritError>>;

pub(super) fn discover(path: &Path) -> DiscoveryResult<Repository> {
    discover_with_options(path, &RepositoryOptions::from_process())
}

/// The session root without handing the caller a repository handle.
pub(crate) fn worktree(path: &Path) -> DiscoveryResult<Option<std::path::PathBuf>> {
    discover(path).map(|repository| repository.work_tree().map(Path::to_path_buf))
}

pub(super) fn discover_with_options(
    path: &Path,
    options: &RepositoryOptions,
) -> DiscoveryResult<Repository> {
    #[cfg(unix)]
    {
        let start = if path.is_absolute() {
            Cow::Borrowed(path)
        } else {
            Cow::Owned(options.environment.discovery_cwd().join(path))
        };
        // TODO(grit): Remove after discovery and ownership checks both preserve path identity.
        require_utf8_repository_path(&start)?;
    }

    // Grit still needs the original start to apply the configured ceiling rules.
    let repo = Repository::discover(Some(path), options).map_err(Report::new)?;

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
        return Err(Report::new(GritError::from(error)));
    }
    Ok(())
}
