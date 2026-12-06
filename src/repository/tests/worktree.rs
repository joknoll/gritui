use super::worker_fixture::{Fixture, changed_line, edit, mutate};
use crate::fixture::git;
use crate::repository::{DiscardApproval, EditAction, PartialSelection, status_diff_snapshot};
use std::fs;

#[test]
fn file_stage_unstage_and_discard() {
    let fixture = Fixture::new();
    fixture.write("changed\ntwo\nthree\n");

    mutate(&fixture.path, edit("file.txt", EditAction::Stage)).expect("stage file");
    assert_eq!(fixture.staged_paths(), "file.txt\n");

    mutate(&fixture.path, edit("file.txt", EditAction::Unstage)).expect("unstage file");
    assert_eq!(fixture.staged_paths(), "");

    mutate(
        &fixture.path,
        edit(
            "file.txt",
            EditAction::Discard {
                opening_generation: 0,
            },
        ),
    )
    .expect("discard file");
    assert_eq!(
        fs::read_to_string(fixture.path.join("file.txt")).expect("read discarded file"),
        "one\ntwo\nthree\n",
    );
}

#[test]
fn stage_deletion_stages_only_a_missing_file() {
    let fixture = Fixture::new();
    mutate(&fixture.path, edit("file.txt", EditAction::StageDeletion))
        .expect_err("the file is still present");
    fs::remove_file(fixture.path.join("file.txt")).expect("delete file");
    mutate(&fixture.path, edit("file.txt", EditAction::Stage)).expect_err("nothing to add");

    mutate(&fixture.path, edit("file.txt", EditAction::StageDeletion)).expect("stage deletion");
    assert_eq!(
        git(&fixture.path, &["diff", "--cached", "--name-status"]),
        "D\tfile.txt\n"
    );
}

#[test]
fn hunk_stage_and_unstage() {
    let fixture = Fixture::new();
    fixture.write("one\ninserted\ntwo\nthree\n");
    let hash = fixture
        .diff(false)
        .hunks
        .first()
        .expect("unstaged hunk")
        .header_hash;

    mutate(
        &fixture.path,
        edit(
            "file.txt",
            EditAction::StagePart {
                selection: PartialSelection::Hunk(hash),
                snapshot: fixture.status_diff(false).stage_snapshot,
            },
        ),
    )
    .expect("stage hunk");
    let staged = fixture.diff(true);
    assert_eq!(staged.hunks.len(), 1);
    let staged_hash = staged.hunks.first().expect("staged hunk").header_hash;

    mutate(
        &fixture.path,
        edit(
            "file.txt",
            EditAction::UnstagePart {
                selection: PartialSelection::Hunk(staged_hash),
                snapshot: status_diff_snapshot(&staged),
            },
        ),
    )
    .expect("unstage hunk");
    assert_eq!(fixture.staged_paths(), "");
}

#[test]
fn line_stage_unstage_and_discard() {
    let fixture = Fixture::new();
    fixture.write("one\ninserted\ntwo\nthree\n");

    mutate(
        &fixture.path,
        edit(
            "file.txt",
            EditAction::StagePart {
                selection: PartialSelection::Line(changed_line(&fixture.diff(false))),
                snapshot: fixture.status_diff(false).stage_snapshot,
            },
        ),
    )
    .expect("stage line");
    let staged = fixture.diff(true);
    mutate(
        &fixture.path,
        edit(
            "file.txt",
            EditAction::UnstagePart {
                selection: PartialSelection::Line(changed_line(&staged)),
                snapshot: status_diff_snapshot(&staged),
            },
        ),
    )
    .expect("unstage line");
    assert_eq!(fixture.staged_paths(), "");

    let worktree = fixture.status_diff(false);
    mutate(
        &fixture.path,
        edit(
            "file.txt",
            EditAction::DiscardPart {
                selection: PartialSelection::Line(changed_line(&worktree.diff)),
                approval: DiscardApproval {
                    generation: 0,
                    snapshot: worktree.discard_snapshot.expect("discard snapshot"),
                },
            },
        ),
    )
    .expect("discard line");
    assert_eq!(
        fs::read_to_string(fixture.path.join("file.txt")).expect("read discarded line"),
        "one\ntwo\nthree\n",
    );
}

// The worker routes the directory to bulk staging.
#[test]
fn staging_a_collapsed_untracked_directory_stages_its_files() {
    let fixture = Fixture::new();
    git(
        &fixture.path,
        &["config", "--local", "status.showUntrackedFiles", "normal"],
    );
    fs::create_dir(fixture.path.join("dir")).expect("create untracked directory");
    for name in ["a.txt", "b.txt"] {
        fs::write(fixture.path.join("dir").join(name), name).expect("write untracked file");
    }

    mutate(&fixture.path, edit("dir", EditAction::Stage)).expect("stage collapsed directory");
    assert_eq!(fixture.staged_paths(), "dir/a.txt\ndir/b.txt\n");
}

#[test]
fn staging_nested_untracked_paths_and_glob_names_stays_exact() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.path.join("work")).expect("create untracked directory");
    for name in [
        "work/pixel-heart.html",
        "work/other.html",
        "work/a*.txt",
        "work/aX.txt",
    ] {
        fs::write(fixture.path.join(name), name).expect("write untracked file");
    }
    mutate(
        &fixture.path,
        edit("work/pixel-heart.html", EditAction::Stage),
    )
    .expect("stage nested untracked file");
    assert_eq!(fixture.staged_paths(), "work/pixel-heart.html\n");
    // The pathspec is literal, so `a*.txt` does not stage `aX.txt`.
    mutate(&fixture.path, edit("work/a*.txt", EditAction::Stage)).expect("stage glob-like name");
    assert_eq!(
        fixture.staged_paths(),
        "work/a*.txt\nwork/pixel-heart.html\n"
    );
}
