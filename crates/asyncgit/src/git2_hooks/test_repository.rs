// Adapted from GitUI. See crates/git2-testing/LICENSE.md.
use crate::sync::tests::sandbox_config_files;
use git2::Repository;
use tempfile::TempDir;

pub(crate) fn repo_init() -> (TempDir, Repository) {
    sandbox_config_files();
    let td = TempDir::new().unwrap();
    let repo = Repository::init(td.path()).unwrap();
    {
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "name").unwrap();
        config.set_str("user.email", "email").unwrap();

        let mut index = repo.index().unwrap();
        let id = index.write_tree().unwrap();

        let tree = repo.find_tree(id).unwrap();
        let sig = repo.signature().unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
            .unwrap();
    }

    (td, repo)
}

/// Same as `repo_init`, but the repo is a bare repo (--bare)
pub(crate) fn repo_init_bare() -> (TempDir, Repository) {
    sandbox_config_files();

    let tmp_repo_dir = TempDir::new().unwrap();
    let bare_repo = Repository::init_bare(tmp_repo_dir.path()).unwrap();

    (tmp_repo_dir, bare_repo)
}
