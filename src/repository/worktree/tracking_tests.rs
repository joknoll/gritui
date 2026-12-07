use super::scan_status;
use crate::{
    fixture::{git, init_repo, stage_and_commit},
    repository::SessionTarget,
};

#[test]
fn status_tracks_local_refs_across_refreshes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    init_repo(root);
    let target = SessionTarget::discover(root).unwrap();
    let mut cache = None;
    let mut scan = || scan_status(&target, 1, &mut cache).unwrap().0.tracking;
    assert_eq!(scan(), "unborn");
    std::fs::write(root.join("f"), "1").unwrap();
    stage_and_commit(root, "f", "one");
    assert_eq!(scan(), "no upstream");
    git(root, &["config", "branch.main.remote", "origin"]);
    git(root, &["config", "branch.main.merge", "refs/heads/topic"]);
    let reference = "refs/remotes/origin/topic";
    assert_eq!(scan(), "upstream origin/topic (missing locally)");
    git(root, &["update-ref", reference, "HEAD"]);
    assert_eq!(scan(), "upstream origin/topic ↑0 ↓0");
    std::fs::write(root.join("f"), "2").unwrap();
    stage_and_commit(root, "f", "two");
    assert_eq!(scan(), "upstream origin/topic ↑1 ↓0");
    assert_eq!(scan(), "upstream origin/topic ↑1 ↓0");
    git(root, &["update-ref", reference, "HEAD"]);
    git(root, &["reset", "--hard", "HEAD~1"]);
    assert_eq!(scan(), "upstream origin/topic ↑0 ↓1");
    std::fs::write(root.join("f"), "3").unwrap();
    stage_and_commit(root, "f", "three");
    assert_eq!(scan(), "upstream origin/topic ↑1 ↓1");
    // An unreadable tracking commit must not hide Status rows or reuse old counts.
    std::fs::write(
        target.git_dir().join(reference),
        "1234567890123456789012345678901234567890\n",
    )
    .unwrap();
    assert_eq!(scan(), "upstream origin/topic (counts unavailable)");
    git(root, &["checkout", "--detach"]);
    assert_eq!(scan(), "");
}
