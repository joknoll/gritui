use super::worker_fixture::{Fixture, mutate};
use crate::fixture::{git, git_command, stage_and_commit};
use crate::repository::{Mutation, ResetKind};

#[test]
fn creating_remote_tracking_branch_sets_upstream_and_checks_out() {
    let fixture = Fixture::new();
    let head = fixture.head();
    git(
        &fixture.path,
        &["remote", "add", "origin", "/unused-remote"],
    );
    git(
        &fixture.path,
        &["update-ref", "refs/remotes/origin/topic", &head],
    );

    mutate(
        &fixture.path,
        Mutation::CreateBranch {
            name: "topic".into(),
            target: head,
            checkout: true,
            upstream: Some("refs/remotes/origin/topic".into()),
        },
    )
    .expect("create tracking branch");

    assert_eq!(
        git(&fixture.path, &["symbolic-ref", "HEAD"]).trim(),
        "refs/heads/topic"
    );
    assert_eq!(
        git(
            &fixture.path,
            &["rev-parse", "--symbolic-full-name", "topic@{upstream}"]
        )
        .trim(),
        "refs/remotes/origin/topic"
    );
}

#[test]
fn creating_plain_branch_does_not_set_upstream() {
    let fixture = Fixture::new();
    let head = fixture.head();
    mutate(
        &fixture.path,
        Mutation::CreateBranch {
            name: "plain".into(),
            target: head.clone(),
            checkout: false,
            upstream: None,
        },
    )
    .expect("create plain branch");
    assert_eq!(
        git(
            &fixture.path,
            &["rev-parse", "--verify", "refs/heads/plain"]
        )
        .trim(),
        head
    );
    assert_ne!(
        git(&fixture.path, &["symbolic-ref", "HEAD"]).trim(),
        "refs/heads/plain"
    );
    assert_eq!(
        git(
            &fixture.path,
            &["for-each-ref", "--format=%(upstream)", "refs/heads/plain"]
        )
        .trim(),
        ""
    );
}

#[test]
fn renaming_branch_to_its_own_name_keeps_refs_and_config() {
    let fixture = Fixture::new();
    git(&fixture.path, &["branch", "topic"]);
    git(&fixture.path, &["config", "branch.topic.remote", "origin"]);
    git(
        &fixture.path,
        &["config", "branch.topic.merge", "refs/heads/topic"],
    );
    let before = branch_refs(&fixture);

    // `git branch -m <name> <name>` succeeds, for checked-out branch too. Git also records
    // rename reflog entry; whether one is written is Grit's behavior, not app's.
    for (reference, name) in [("refs/heads/topic", "topic"), ("refs/heads/main", "main")] {
        mutate(
            &fixture.path,
            Mutation::RenameBranch {
                reference: reference.into(),
                name: name.into(),
            },
        )
        .expect("rename branch to its own name");
    }
    assert_eq!(branch_refs(&fixture), before);
}

#[test]
fn renaming_onto_an_existing_branch_fails_without_changes() {
    let fixture = Fixture::new();
    git(&fixture.path, &["branch", "topic"]);
    git(&fixture.path, &["config", "branch.topic.remote", "origin"]);
    let before = branch_state(&fixture);

    assert!(
        mutate(
            &fixture.path,
            Mutation::RenameBranch {
                reference: "refs/heads/topic".into(),
                name: "main".into(),
            },
        )
        .is_err(),
        "renaming onto another existing branch must fail"
    );
    assert_eq!(branch_state(&fixture), before);
}

/// Refs, HEAD and branch config, for comparing before and after.
fn branch_refs(fixture: &Fixture) -> String {
    let path = &fixture.path;
    [
        git(path, &["for-each-ref", "--format=%(refname) %(objectname)"]),
        git(path, &["symbolic-ref", "HEAD"]),
        git(path, &["config", "--local", "--get-regexp", "^branch\\."]),
    ]
    .join("\n")
}

/// `branch_refs` plus branch reflogs, for operation that must not write at all.
fn branch_state(fixture: &Fixture) -> String {
    let path = &fixture.path;
    [
        branch_refs(fixture),
        git(
            path,
            &["reflog", "show", "--format=%H %gs", "refs/heads/main"],
        ),
        git(
            path,
            &["reflog", "show", "--format=%H %gs", "refs/heads/topic"],
        ),
    ]
    .join("\n")
}

#[test]
fn missing_tracking_branch_does_not_create_local_branch() {
    let fixture = Fixture::new();
    let head = fixture.head();
    assert!(
        mutate(
            &fixture.path,
            Mutation::CreateBranch {
                name: "missing".into(),
                target: head,
                checkout: false,
                upstream: Some("refs/remotes/origin/missing".into()),
            },
        )
        .is_err()
    );
    let missing = git_command(&fixture.path)
        .args(["show-ref", "--verify", "--quiet", "refs/heads/missing"])
        .output()
        .expect("check for missing branch");
    assert_eq!(missing.status.code(), Some(1), "{missing:?}");
}

#[test]
fn reset_moves_the_branch_to_any_commit_like_git() {
    let fixture = Fixture::new();
    let reset = |kind, target: &str, observed_tip: String| {
        mutate(
            &fixture.path,
            Mutation::Reset {
                kind,
                target: target.to_owned(),
                branch: "refs/heads/main".into(),
                observed_tip,
            },
        )
    };
    git(&fixture.path, &["switch", "-q", "-c", "side"]);
    fixture.write("side\n");
    stage_and_commit(&fixture.path, "file.txt", "side");
    let side = fixture.head();
    git(&fixture.path, &["switch", "-q", "main"]);
    fixture.write("main\n");
    stage_and_commit(&fixture.path, "file.txt", "main");

    // `git reset --soft side`, though side is not an ancestor of main.
    reset(ResetKind::Soft, &side, fixture.head()).expect("soft reset to another branch");
    assert_eq!(fixture.head(), side);
    assert_eq!(git(&fixture.path, &["show", ":file.txt"]), "main\n");

    // `git reset --mixed HEAD` resets to tip itself.
    reset(ResetKind::Mixed, &side, side.clone()).expect("mixed reset to the tip");
    assert_eq!(fixture.head(), side);
    assert_eq!(git(&fixture.path, &["show", ":file.txt"]), "side\n");
}
