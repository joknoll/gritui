use std::collections::HashSet;

use notify::{Config, PollWatcher, RecursiveMode, Watcher};

use notify::{
    Event, EventKind,
    event::{CreateKind, DataChange, ModifyKind, RemoveKind},
};

use super::events::classify;
use super::paths::{WatchSpec, add_worktree_watches, replace_watches};
use crate::app::RefreshScope;
use crate::fixture::{git, init_repo};
use crate::repository::SessionTarget;

#[test]
fn ticket_store_writes_reload_tickets_without_refreshing_status_or_watches() {
    let git_dir = std::path::Path::new("/repo/.git");
    let event = |kind, name: &str| Event::new(kind).add_path(git_dir.join(name));
    let modify = EventKind::Modify(ModifyKind::Data(DataChange::Any));
    for (kind, name) in [
        (EventKind::Create(CreateKind::File), "git-meta.sqlite-wal"),
        (modify, "git-meta.sqlite"),
        (EventKind::Remove(RemoveKind::File), "git-meta.sqlite-wal"),
    ] {
        let outcome = classify(&event(kind, name), git_dir, git_dir);
        assert!(outcome.tickets, "{name}");
        assert!(!outcome.rebuild, "{name}");
        assert_eq!(outcome.scope, RefreshScope::None, "{name}");
    }
    // Readers write the shared-memory index, so it must not reload the board.
    let index = classify(
        &event(EventKind::Create(CreateKind::File), "git-meta.sqlite-shm"),
        git_dir,
        git_dir,
    );
    assert!(!index.tickets && !index.rebuild);
    assert_eq!(index.scope, RefreshScope::None);

    let other = classify(&event(modify, "index"), git_dir, git_dir);
    assert!(!other.tickets);
    assert_eq!(other.scope, RefreshScope::Status);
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
    let mut installed = HashSet::from([removed.clone()]);

    replace_watches(&mut watcher, &mut installed, HashSet::new()).expect("rebuild watches");
    assert!(installed.is_empty());

    let desired = HashSet::from([removed.clone()]);
    replace_watches(&mut watcher, &mut installed, desired).expect("reinstall watch");
    assert!(installed.contains(&removed));
    watcher
        .unwatch(&removed.path)
        .expect("backend installed watch again");
}
