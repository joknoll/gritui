use super::worker_fixture::{Fixture, mutate};
use crate::git_fixture::{git, git_command};
use crate::repository::Mutation;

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
    assert_eq!(
        git(
            &fixture.path,
            &["config", "--local", "--get", "branch.topic.remote"]
        )
        .trim(),
        "origin"
    );
    assert_eq!(
        git(
            &fixture.path,
            &["config", "--local", "--get", "branch.topic.merge"]
        )
        .trim(),
        "refs/heads/topic"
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
