use super::worker_fixture::{Fixture, changed_line, mutate};
use crate::repository::{DiffKey, DiscardApproval, Mutation, StatusItemType, status_diff_snapshot};
use std::fs;

#[test]
fn file_stage_unstage_and_revert() {
    let fixture = Fixture::new();
    fixture.write("changed\ntwo\nthree\n");

    mutate(
        &fixture.path,
        Mutation::StageFile {
            path: "file.txt".into(),
            status: StatusItemType::Modified,
        },
    )
    .expect("stage file");
    assert_eq!(fixture.staged_paths(), "file.txt\n");

    mutate(
        &fixture.path,
        Mutation::UnstageFile {
            path: "file.txt".into(),
        },
    )
    .expect("unstage file");
    assert_eq!(fixture.staged_paths(), "");

    mutate(
        &fixture.path,
        Mutation::RevertFile {
            path: "file.txt".into(),
            opening_generation: 0,
        },
    )
    .expect("revert file");
    assert_eq!(
        fs::read_to_string(fixture.path.join("file.txt")).expect("read reverted file"),
        "one\ntwo\nthree\n",
    );
}

#[test]
fn hunk_stage_and_unstage() {
    let fixture = Fixture::new();
    fixture.write("one\ninserted\ntwo\nthree\n");
    let hash = fixture.diff(false).hunks[0].header_hash;
    let key = DiffKey {
        path: "file.txt".into(),
        staged: false,
    };

    mutate(
        &fixture.path,
        Mutation::StageHunk {
            key: key.clone(),
            hash,
            snapshot: fixture.status_diff(false).stage_snapshot,
        },
    )
    .expect("stage hunk");
    let staged = fixture.diff(true);
    assert_eq!(staged.hunks.len(), 1);

    mutate(
        &fixture.path,
        Mutation::UnstageHunk {
            key: DiffKey {
                staged: true,
                ..key
            },
            hash: staged.hunks[0].header_hash,
            snapshot: status_diff_snapshot(&staged),
        },
    )
    .expect("unstage hunk");
    assert_eq!(fixture.staged_paths(), "");
}

#[test]
fn line_stage_unstage_and_revert() {
    let fixture = Fixture::new();
    fixture.write("one\ninserted\ntwo\nthree\n");
    let key = DiffKey {
        path: "file.txt".into(),
        staged: false,
    };

    mutate(
        &fixture.path,
        Mutation::StageLine {
            key: key.clone(),
            line: changed_line(&fixture.diff(false)),
            snapshot: fixture.status_diff(false).stage_snapshot,
        },
    )
    .expect("stage line");
    let staged = fixture.diff(true);
    mutate(
        &fixture.path,
        Mutation::UnstageLine {
            key: DiffKey {
                staged: true,
                ..key.clone()
            },
            line: changed_line(&staged),
            snapshot: status_diff_snapshot(&staged),
        },
    )
    .expect("unstage line");
    assert_eq!(fixture.staged_paths(), "");

    let worktree = fixture.status_diff(false);
    mutate(
        &fixture.path,
        Mutation::RevertLine {
            key,
            line: changed_line(&worktree.diff),
            approval: DiscardApproval {
                generation: 0,
                snapshot: worktree.discard_snapshot.expect("discard snapshot"),
            },
        },
    )
    .expect("revert line");
    assert_eq!(
        fs::read_to_string(fixture.path.join("file.txt")).expect("read reverted line"),
        "one\ntwo\nthree\n",
    );
}
