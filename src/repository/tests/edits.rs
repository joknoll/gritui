//! Edge cases of Status edits: raw paths, line endings, stale selections and concurrent writers.

use super::worker_fixture::{Fixture, changed_line, edit, install_hook, mutate};
use crate::{
    fixture::{git, git_bytes, stage_and_commit},
    repository::{
        DiscardApproval, EditAction, PartialSelection, error::STATUS_SELECTION_CHANGED,
        status_diff_snapshot, worker, worktree::status,
    },
};
use std::fs;

#[cfg(unix)]
#[test]
fn unstage_status_path_preserves_the_raw_name() {
    use grit_lib::repo_relpath::storage_bytes;
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

    let fixture = Fixture::new();
    let root = &fixture.path;
    let raw = b"path-\xff".as_slice();
    let raw_path = root.join(OsStr::from_bytes(raw));
    let twin = "path-\u{fffd}";
    let twin_path = root.join(twin);
    fs::write(&raw_path, b"raw baseline\n").expect("write raw path");
    fs::write(&twin_path, b"UTF-8 baseline\n").expect("write UTF-8 path");
    stage_and_commit(root, ".", "track both paths");
    fs::write(&raw_path, b"raw edit\n").expect("edit raw path");
    fs::write(&twin_path, b"UTF-8 edit\n").expect("edit UTF-8 path");
    git(root, &["add", "--", "."]);

    let (rows, targets) = status(&fixture.target, 0).expect("load Status");
    assert_eq!(rows.staged.len(), 2);
    let row = rows
        .staged
        .iter()
        .find(|row| storage_bytes(&row.path) == raw)
        .expect("raw path in Status");
    worker::mutate(
        &fixture.target,
        edit(&row.path, EditAction::Unstage),
        Some((0, &targets)),
    )
    .expect("unstage raw path from Status");

    assert_eq!(
        git_bytes(
            root,
            &["diff", "--cached", "--name-only", "--no-renames", "-z"]
        ),
        format!("{twin}\0").as_bytes(),
    );
    assert_eq!(
        git_bytes(root, &["diff", "--name-only", "--no-renames", "-z"]),
        b"path-\xff\0",
    );
}

#[test]
fn partial_edits_copy_crlf_and_unterminated_eof_bytes() {
    let fixture = Fixture::new();
    let root = &fixture.path;
    git(root, &["config", "--local", "core.autocrlf", "false"]);
    let content =
        |first, ending| format!("{first}\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9\r\n{ending}");
    let old_end = "old ending\r\nold EOF";
    let new_end = "new ending\r\nnew EOF";
    let baseline = content("old first", old_end);
    let edited = content("new first", new_end);
    let indexed_bytes = || git_bytes(root, &["cat-file", "blob", ":file.txt"]);
    let worktree_bytes = || fs::read(root.join("file.txt")).expect("read worktree bytes");
    fixture.write(&baseline);
    stage_and_commit(root, "file.txt", "CRLF baseline without a final newline");
    fixture.write(&edited);

    let worktree = fixture.status_diff(false);
    let [_, eof] = worktree.diff.hunks.as_slice() else {
        panic!("expected separate first-line and EOF hunks");
    };
    let eof_selection = PartialSelection::Hunk(eof.header_hash);
    mutate(
        root,
        edit(
            "file.txt",
            EditAction::StagePart {
                selection: eof_selection,
                snapshot: worktree.stage_snapshot,
            },
        ),
    )
    .expect("stage only the EOF hunk");
    assert_eq!(indexed_bytes(), content("old first", new_end).as_bytes());
    assert_eq!(worktree_bytes(), edited.as_bytes());

    let staged = fixture.diff(true);
    let [eof] = staged.hunks.as_slice() else {
        panic!("expected only the staged EOF hunk");
    };
    mutate(
        root,
        edit(
            "file.txt",
            EditAction::UnstagePart {
                selection: PartialSelection::Hunk(eof.header_hash),
                snapshot: status_diff_snapshot(&staged),
            },
        ),
    )
    .expect("unstage the EOF hunk");
    assert_eq!(indexed_bytes(), baseline.as_bytes());
    assert_eq!(worktree_bytes(), edited.as_bytes());

    let worktree = fixture.status_diff(false);
    mutate(
        root,
        edit(
            "file.txt",
            EditAction::DiscardPart {
                selection: eof_selection,
                approval: DiscardApproval {
                    generation: 0,
                    snapshot: worktree.discard_snapshot.expect("discard snapshot"),
                },
            },
        ),
    )
    .expect("discard only the EOF hunk");
    assert_eq!(worktree_bytes(), content("new first", old_end).as_bytes());
}

#[test]
fn discard_refuses_stale_raw_bytes_even_when_display_is_unchanged() {
    let fixture = Fixture::new();
    let root = &fixture.path;
    fs::write(root.join(".gitattributes"), b"file.txt text eol=crlf\n").expect("write attributes");
    stage_and_commit(root, ".gitattributes", "normalize line endings for diff");
    fixture.write("one\r\ninserted\ntwo\r\nthree\r\n");
    let shown = fixture.status_diff(false);
    let selection = PartialSelection::Line(changed_line(&shown.diff));
    let discard = |snapshot| {
        edit(
            "file.txt",
            EditAction::DiscardPart {
                selection,
                approval: DiscardApproval {
                    generation: 0,
                    snapshot,
                },
            },
        )
    };

    // Move one CR without changing the displayed diff or its reported size.
    let newer = "one\ninserted\r\ntwo\r\nthree\r\n";
    fixture.write(newer);
    let fresh = fixture.status_diff(false);
    assert_eq!(
        status_diff_snapshot(&fresh.diff),
        status_diff_snapshot(&shown.diff)
    );

    let error = mutate(
        root,
        discard(shown.discard_snapshot.expect("original discard snapshot")),
    )
    .expect_err("refuse the old approval");
    assert!(
        error.to_string().contains(STATUS_SELECTION_CHANGED),
        "{error}"
    );
    let file = root.join("file.txt");
    assert_eq!(fs::read(&file).expect("read worktree"), newer.as_bytes());

    mutate(
        root,
        discard(fresh.discard_snapshot.expect("fresh discard snapshot")),
    )
    .expect("accept the fresh approval");
    assert_eq!(
        fs::read(file).expect("read discarded worktree"),
        b"one\ntwo\r\nthree\r\n"
    );
}

#[test]
fn unstage_runs_the_post_index_change_hook() {
    let fixture = Fixture::new();
    let root = &fixture.path;
    fixture.write("edited\n");
    git(root, &["add", "--", "file.txt"]);
    let marker = root.join(".git/hook-ran");
    install_hook(
        root,
        "post-index-change",
        &format!("touch '{}'", marker.display()),
    );

    mutate(root, edit("file.txt", EditAction::Unstage)).expect("unstage file");
    assert!(marker.exists());
}

#[test]
fn unstage_restores_the_current_head_entry() {
    let fixture = Fixture::new();
    let root = &fixture.path;
    fixture.write("first selection\n");
    git(root, &["add", "--", "file.txt"]);
    let (_, targets) = status(&fixture.target, 0).expect("load Status");
    fixture.write("committed elsewhere\n");
    stage_and_commit(root, "file.txt", "newer HEAD");
    fixture.write("newer edit\n");
    git(root, &["add", "--", "file.txt"]);

    // Like `git restore --staged`, unstaging uses the HEAD and index of the moment.
    worker::mutate(
        &fixture.target,
        edit("file.txt", EditAction::Unstage),
        Some((0, &targets)),
    )
    .expect("unstage the newer entry");
    assert_eq!(
        git_bytes(root, &["cat-file", "blob", ":file.txt"]),
        b"committed elsewhere\n"
    );
    assert_eq!(fs::read(root.join("file.txt")).unwrap(), b"newer edit\n");
}

#[test]
fn exact_unstage_preserves_newer_unrelated_index_entries() {
    let fixture = Fixture::new();
    let root = &fixture.path;
    fixture.write("selected edit\n");
    git(root, &["add", "--", "file.txt"]);
    let (_, targets) = status(&fixture.target, 0).expect("load Status");
    fs::write(root.join("other.txt"), b"new staging\n").expect("write unrelated file");
    git(root, &["add", "--", "other.txt"]);

    worker::mutate(
        &fixture.target,
        edit("file.txt", EditAction::Unstage),
        Some((0, &targets)),
    )
    .expect("unstage the unchanged selection");
    assert_eq!(
        git_bytes(root, &["cat-file", "blob", ":file.txt"]),
        b"one\ntwo\nthree\n"
    );
    assert_eq!(
        git_bytes(root, &["cat-file", "blob", ":other.txt"]),
        b"new staging\n"
    );
    assert_eq!(fs::read(root.join("file.txt")).unwrap(), b"selected edit\n");
}

#[test]
fn partial_stage_respects_an_existing_index_lock() {
    let fixture = Fixture::new();
    let root = &fixture.path;
    fixture.write("one\ninserted\ntwo\nthree\n");
    let (_, targets) = status(&fixture.target, 0).expect("load Status");
    let shown = fixture.status_diff(false);
    let index = root.join(".git/index");
    let index_before = fs::read(&index).expect("read index before staging");
    let lock = root.join(".git/index.lock");
    fs::write(&lock, b"another writer's lock").expect("hold index lock");

    let stage = edit(
        "file.txt",
        EditAction::StagePart {
            selection: PartialSelection::Line(changed_line(&shown.diff)),
            snapshot: shown.stage_snapshot,
        },
    );
    let error = worker::mutate(&fixture.target, stage, Some((0, &targets)))
        .expect_err("partial stage cannot acquire the index lock");
    assert!(
        error.to_string().contains("locking index for file edit"),
        "{error}"
    );
    assert_eq!(fs::read(lock).expect("read lock"), b"another writer's lock");
    assert_eq!(fs::read(index).expect("read index"), index_before);
}
