use std::collections::HashSet;

use notify::{Config, ErrorKind, PollWatcher, RecursiveMode, Watcher};

use super::paths::{WatchSpec, add_worktree_watches, metadata_watches, replace_watches};
use crate::app::RefreshScope;
use crate::fixture::{git, init_repo};
use crate::repository::SessionTarget;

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
    let target = SessionTarget::discover(root).expect("discover repository");
    let error = add_worktree_watches(&target, &mut HashSet::new()).expect_err("invalid index");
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

    let target = SessionTarget::discover(root).expect("discover repository");
    let mut watches = HashSet::new();
    add_worktree_watches(&target, &mut watches).expect("discover watches");
    let root = target.worktree();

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

#[test]
fn removing_a_watch_already_gone_from_the_backend_clears_the_installed_entry() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let removed = WatchSpec {
        path: directory.path().join("removed"),
        mode: RecursiveMode::NonRecursive,
    };
    std::fs::create_dir(&removed.path).expect("watched directory");
    let mut watcher = PollWatcher::new(|_| {}, Config::default()).expect("watcher");
    watcher
        .watch(&removed.path, removed.mode)
        .expect("install watch");
    let mut installed = HashSet::from([removed.clone()]);
    // Simulate a backend that dropped the watch when the directory disappeared.
    watcher
        .unwatch(&removed.path)
        .expect("remove backend watch");
    std::fs::remove_dir(&removed.path).expect("remove watched directory");
    let error = watcher
        .unwatch(&removed.path)
        .expect_err("backend already dropped watch");
    assert!(matches!(error.kind, ErrorKind::WatchNotFound));

    replace_watches(&mut watcher, &mut installed, HashSet::new()).expect("rebuild watches");
    assert!(installed.is_empty());

    std::fs::create_dir(&removed.path).expect("recreate watched directory");
    let desired = HashSet::from([removed.clone()]);
    replace_watches(&mut watcher, &mut installed, desired).expect("reinstall watch");
    assert!(installed.contains(&removed));
    watcher
        .unwatch(&removed.path)
        .expect("backend installed watch again");
}
