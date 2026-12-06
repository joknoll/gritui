use std::collections::HashSet;

use notify::RecursiveMode;

use super::paths::{WatchSpec, add_worktree_watches, metadata_watches};
use crate::app::RefreshScope;
use crate::fixture::{git, init_repo};
use crate::repository::WatchTopology;

#[test]
fn refresh_scope_only_upgrades() {
    let mut scope = RefreshScope::Status;
    scope.merge(RefreshScope::History);
    scope.merge(RefreshScope::Status);
    assert_eq!(scope, RefreshScope::History);
}

#[test]
fn metadata_watches_are_deduplicated_for_normal_worktrees() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let git_dir = directory.path().join(".git");
    std::fs::create_dir_all(git_dir.join("refs")).expect("Git metadata directory");

    let watches = metadata_watches(&git_dir, &git_dir);

    assert_eq!(watches.len(), 2);
    assert!(watches.contains(&WatchSpec {
        path: git_dir,
        mode: RecursiveMode::NonRecursive
    }));
}

#[test]
fn invalid_index_reports_the_watch_step_before_the_cause() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    init_repo(root);
    std::fs::write(root.join(".git/index"), b"broken index").expect("invalid index fixture");
    let repository = WatchTopology::open(root).expect("discover repository");
    let error =
        add_worktree_watches(&repository, root, &mut HashSet::new()).expect_err("invalid index");
    let summary = crate::report::error_summary(&error);
    assert!(
        summary.starts_with("repository watcher path discovery failed (loading watcher index): "),
        "{summary}"
    );
}

#[test]
fn worktree_watches_include_visible_paths_and_exclude_ignored_trees() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let root = directory.path();
    init_repo(root);
    std::fs::create_dir_all(root.join("src")).expect("source directory");
    std::fs::create_dir_all(root.join("scratch/deep")).expect("untracked directory");
    std::fs::create_dir_all(root.join("node_modules/package")).expect("ignored directory");
    std::fs::write(root.join(".gitignore"), "node_modules/\n").expect("ignore file");
    std::fs::write(root.join("src/lib.rs"), "").expect("tracked file");
    std::fs::write(root.join("scratch/deep/file"), "").expect("untracked file");
    std::fs::write(root.join("node_modules/package/file"), "").expect("ignored file");
    git(root, &["add", "--", ".gitignore", "src/lib.rs"]);

    let repository = WatchTopology::open(root).expect("discover repository");
    let mut watches = HashSet::new();
    add_worktree_watches(&repository, root, &mut watches).expect("discover watches");

    for path in ["src", "scratch", "scratch/deep"] {
        assert!(watches.contains(&WatchSpec {
            path: root.join(path),
            mode: RecursiveMode::NonRecursive,
        }));
    }
    assert!(
        !watches
            .iter()
            .any(|watch| watch.path.starts_with(root.join("node_modules")))
    );
}
