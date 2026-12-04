use super::worker_fixture::{Fixture, changed_line, edit, mutate, mutate_during_revert};
use crate::fixture::git;
use crate::repository::{
    DiscardApproval, EditAction, PartialSelection, error::REVERT_ALLOWS_EXACT_EDITS,
    status_diff_snapshot,
};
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
    let hash = fixture.diff(false).hunks[0].header_hash;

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

    mutate(
        &fixture.path,
        edit(
            "file.txt",
            EditAction::UnstagePart {
                selection: PartialSelection::Hunk(staged.hunks[0].header_hash),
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

// The worker routes the directory to bulk staging (see the revert test below), but pinned
// grit-lib's `stage_on` rejects the literal pathspec of a file below an untracked directory,
// which `git add` accepts.
#[test]
#[ignore = "pinned grit-lib does not match literal pathspecs below an untracked directory"]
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

/// A collapsed directory and an exact file both arrive as `EditAction::Stage`; only the
/// directory, routed to bulk staging, is refused during a revert.
#[test]
fn an_active_revert_allows_only_exact_staging_and_unstaging() {
    let fixture = Fixture::new();
    git(
        &fixture.path,
        &["config", "--local", "status.showUntrackedFiles", "normal"],
    );
    fs::create_dir(fixture.path.join("dir")).expect("create untracked directory");
    fs::write(fixture.path.join("dir/a.txt"), "a").expect("write untracked file");
    fixture.write("changed\ntwo\nthree\n");

    for blocked in [
        edit("dir", EditAction::Stage),
        edit(
            "file.txt",
            EditAction::Discard {
                opening_generation: 0,
            },
        ),
    ] {
        let error = mutate_during_revert(&fixture.path, blocked, true)
            .expect_err("blocked during a revert");
        assert_eq!(
            error.format_current_context().to_string(),
            REVERT_ALLOWS_EXACT_EDITS
        );
    }
    assert_eq!(fixture.staged_paths(), "");
    assert_eq!(
        fs::read_to_string(fixture.path.join("file.txt")).expect("read kept edit"),
        "changed\ntwo\nthree\n",
    );

    mutate_during_revert(&fixture.path, edit("file.txt", EditAction::Stage), true)
        .expect("exact stage during a revert");
    mutate_during_revert(&fixture.path, edit("file.txt", EditAction::Unstage), true)
        .expect("exact unstage during a revert");
    assert_eq!(fixture.staged_paths(), "");
}
