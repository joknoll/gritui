//! The repository handle that signs commits for commit, revert and reword.
use grit_lib::{
    config::{
        ConfigSet,
        environment::{ConfigOverride, RepositoryOptions},
    },
    repo::Repository,
};
use rootcause::prelude::ResultExt;

use super::{RepositoryError, RepositoryResult, SessionTarget, error::fail};

// TODO(grit): Drop this when SSH signing expands `~/` using the repository environment.
// Until then, resolve the key in a signing-only handle without changing Git config.
pub(super) fn signing_repository(
    session: &SessionTarget,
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
    let resolved = path
        .to_str()
        .ok_or_else(|| fail("SSH signing key path is not UTF-8"))?;
    let setting = ConfigOverride::new("user.signingkey", Some(resolved.to_owned()))
        .context(RepositoryError::Operation("resolving SSH signing key"))?;
    environment.push_config_override(&setting);
    let options = RepositoryOptions::with_environment(environment);
    let signing = session
        .open_with_options(&options)
        .context(RepositoryError::Operation("opening signing repository"))?;
    Ok(Some(signing))
}
