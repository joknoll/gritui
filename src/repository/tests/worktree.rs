use super::worker_fixture::{Fixture, changed_line, edit, mutate};
use crate::fixture::{git, git_command, init_repo, stage_and_commit};
use crate::repository::{
    DiscardApproval, EditAction, Mutation, PartialSelection, PathScope, status_diff_snapshot,
    worker, worktree::status,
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

// Like `git add`, staging deleted row stages whatever is on disk by then.
#[test]
fn stage_stages_a_deletion_or_the_restored_file() {
    let fixture = Fixture::new();
    let staged = || git(&fixture.path, &["diff", "--cached", "--name-status"]);
    fs::remove_file(fixture.path.join("file.txt")).expect("delete file");
    let (_, targets) = status(&fixture.target, 0).expect("load Status");
    fixture.write("restored\n");
    worker::mutate(
        &fixture.target,
        edit("file.txt", EditAction::Stage),
        Some((0, &targets)),
    )
    .expect("stage restored file");
    assert_eq!(staged(), "M\tfile.txt\n");

    git(&fixture.path, &["reset", "-q"]);
    fs::remove_file(fixture.path.join("file.txt")).expect("delete file again");
    mutate(&fixture.path, edit("file.txt", EditAction::Stage)).expect("stage deletion");
    assert_eq!(staged(), "D\tfile.txt\n");
}

// Like `git add`, staging conflict resolved by deletion removes all its stages.
#[test]
fn stage_resolves_a_conflict_by_deletion() {
    let fixture = Fixture::new();
    let root = &fixture.path;
    git(root, &["checkout", "-q", "-b", "side"]);
    git(root, &["rm", "-q", "file.txt"]);
    git(root, &["commit", "-q", "-m", "delete"]);
    git(root, &["checkout", "-q", "main"]);
    fixture.write("modified\n");
    git(root, &["commit", "-q", "-a", "-m", "modify"]);
    let merge = git_command(root)
        .args(["merge", "side"])
        .output()
        .expect("run merge");
    assert!(!merge.status.success(), "merge must conflict");
    fs::remove_file(root.join("file.txt")).expect("resolve by deleting");

    mutate(root, edit("file.txt", EditAction::Stage)).expect("stage resolution");
    assert_eq!(git(root, &["status", "--porcelain"]), "D  file.txt\n");
}

// Like `git add sub` and `git add -A`, staging submodule records its checked-out commit.
#[test]
fn stage_records_a_moved_submodule_commit() {
    let fixture = Fixture::new();
    let root = &fixture.path;
    let library = tempfile::tempdir().expect("temporary submodule");
    let lib = library.path();
    init_repo(lib);
    for content in ["one\n", "two\n"] {
        fs::write(lib.join("lib.txt"), content).expect("write submodule file");
        stage_and_commit(lib, "lib.txt", content);
    }
    let lib_url = lib.to_str().expect("UTF-8 submodule path");
    git(
        root,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            lib_url,
            "sub",
        ],
    );
    git(root, &["commit", "-q", "-m", "add submodule"]);
    git(&root.join("sub"), &["checkout", "-q", "HEAD~1"]);
    let moved = git(&root.join("sub"), &["rev-parse", "HEAD"]);
    let staged = || git(root, &["rev-parse", ":sub"]);

    mutate(root, edit("sub", EditAction::Stage)).expect("stage submodule");
    assert_eq!(staged(), moved);
    git(root, &["reset", "-q"]);
    mutate(root, Mutation::StageBulk(PathScope::All)).expect("stage all");
    assert_eq!(staged(), moved);
}

// Like `git add emb` and `git add -A`, untracked repository is staged as its commit.
#[test]
fn stage_adds_an_embedded_repository() {
    let fixture = Fixture::new();
    let root = &fixture.path;
    let emb = root.join("dir/emb");
    fs::create_dir_all(&emb).expect("create embedded repository");
    init_repo(&emb);
    fs::write(emb.join("e"), "e\n").expect("write embedded file");
    stage_and_commit(&emb, "e", "embedded");
    fs::write(root.join("dir/f"), "f\n").expect("write sibling file");
    let head = git(&emb, &["rev-parse", "HEAD"]);
    let staged = || git(root, &["rev-parse", ":dir/emb"]);

    mutate(root, edit("dir/emb", EditAction::Stage)).expect("stage embedded repository");
    assert_eq!(staged(), head);
    git(root, &["reset", "-q"]);
    mutate(root, Mutation::StageBulk(PathScope::All)).expect("stage all");
    assert_eq!(staged(), head);
    git(root, &["reset", "-q"]);
    git(
        root,
        &["config", "--local", "status.showUntrackedFiles", "normal"],
    );
    mutate(root, edit("dir", EditAction::Stage)).expect("stage collapsed directory");
    assert_eq!(fixture.staged_paths(), "dir/emb\ndir/f\n");
    assert_eq!(staged(), head);
}

// Git reads `false` as `no` and `true` as `normal`; GritUI defaults to `all`.
#[test]
fn untracked_mode_accepts_git_boolean_spellings() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.path.join("dir")).expect("create untracked directory");
    fs::write(fixture.path.join("dir/new.txt"), "new\n").expect("write untracked file");
    let untracked = || -> Vec<String> {
        let (rows, _) = status(&fixture.target, 0).expect("load Status");
        rows.unstaged.into_iter().map(|row| row.path).collect()
    };
    assert_eq!(untracked(), ["dir/new.txt"]);
    for (value, shown) in [
        ("false", &[][..]),
        ("off", &[]),
        ("0", &[]),
        ("true", &["dir"]),
        ("yes", &["dir"]),
        ("1", &["dir"]),
    ] {
        git(
            &fixture.path,
            &["config", "--local", "status.showUntrackedFiles", value],
        );
        assert_eq!(untracked(), shown, "{value}");
    }
}

// Like `git add` and `git clean`, edits ignore `status.showUntrackedFiles` set after Status.
#[test]
fn untracked_edits_ignore_a_changed_display_mode() {
    let fixture = Fixture::new();
    let root = &fixture.path;
    fs::create_dir(root.join("dir")).expect("create untracked directory");
    for name in ["new.txt", "gone.txt", "dir/bulk.txt"] {
        fs::write(root.join(name), name).expect("write untracked file");
    }
    let (_, targets) = status(&fixture.target, 0).expect("load Status");
    git(
        root,
        &["config", "--local", "status.showUntrackedFiles", "no"],
    );
    let apply = |mutation| worker::mutate(&fixture.target, mutation, Some((0, &targets)));

    apply(edit("new.txt", EditAction::Stage)).expect("stage untracked file");
    apply(Mutation::StageBulk(PathScope::Directory("dir".into()))).expect("stage directory");
    let discard = EditAction::Discard {
        opening_generation: 0,
    };
    apply(edit("gone.txt", discard)).expect("discard untracked file");
    assert_eq!(fixture.staged_paths(), "dir/bulk.txt\nnew.txt\n");
    assert!(!root.join("gone.txt").exists());
}

#[test]
fn bulk_stage_reads_sparse_index_booleans() {
    let fixture = Fixture::new();
    let root = &fixture.path;
    for dir in ["in", "out"] {
        fs::create_dir(root.join(dir)).expect("create directory");
        fs::write(root.join(dir).join("f"), "f\n").expect("write file");
    }
    stage_and_commit(root, ".", "two directories");
    git(
        root,
        &["sparse-checkout", "set", "--cone", "--sparse-index", "in"],
    );
    // `sparse-checkout` writes both flags to worktree config.
    git(
        root,
        &["config", "--worktree", "core.sparseCheckout", "yes"],
    );
    git(root, &["config", "--worktree", "index.sparse", "1"]);
    fixture.write("edited\n");

    mutate(root, Mutation::StageBulk(PathScope::All)).expect("stage all");
    assert_eq!(fixture.staged_paths(), "file.txt\n");
    assert!(git(root, &["ls-files", "--sparse"]).contains("out/\n"));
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

// Worker routes directory to bulk staging.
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
    // Pathspec is literal, so `a*.txt` does not stage `aX.txt`.
    mutate(&fixture.path, edit("work/a*.txt", EditAction::Stage)).expect("stage glob-like name");
    assert_eq!(
        fixture.staged_paths(),
        "work/a*.txt\nwork/pixel-heart.html\n"
    );
}

// Like `git add`, staged path replaces index entries it clashes with.
#[test]
fn staging_a_path_replaces_clashing_index_entries() {
    let fixture = Fixture::new();
    let root = &fixture.path;
    fs::create_dir(root.join("dir")).expect("create tracked directory");
    fs::write(root.join("dir/old"), "old\n").expect("write tracked child");
    fs::write(root.join("leaf"), "leaf\n").expect("write tracked file");
    stage_and_commit(root, ".", "track directory and file");
    fs::remove_dir_all(root.join("dir")).expect("remove tracked directory");
    fs::write(root.join("dir"), "file\n").expect("replace directory with file");
    fs::remove_file(root.join("leaf")).expect("remove tracked file");
    fs::create_dir(root.join("leaf")).expect("replace file with directory");
    fs::write(root.join("leaf/new"), "new\n").expect("write child");

    mutate(root, edit("dir", EditAction::Stage)).expect("stage file over directory");
    mutate(root, edit("leaf/new", EditAction::Stage)).expect("stage directory over file");
    assert_eq!(git(root, &["ls-files"]), "dir\nfile.txt\nleaf/new\n");
    git(root, &["write-tree"]);
}

#[test]
fn staging_a_collapsed_directory_replaces_a_tracked_file() {
    let fixture = Fixture::new();
    let root = &fixture.path;
    git(
        root,
        &["config", "--local", "status.showUntrackedFiles", "normal"],
    );
    fs::remove_file(root.join("file.txt")).expect("remove tracked file");
    fs::create_dir(root.join("file.txt")).expect("replace file with directory");
    fs::write(root.join("file.txt/new"), "new\n").expect("write child");

    mutate(root, edit("file.txt", EditAction::Stage)).expect("stage collapsed directory");
    assert_eq!(git(root, &["ls-files"]), "file.txt/new\n");
}
