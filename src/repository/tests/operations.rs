use super::worker_fixture::{Fixture, install_hook};
use crate::git_fixture::git;
use crate::repository::RemoteOperation;
use crate::repository::{
    Command, CommitKind, Completion, OperationKind, RepositoryWorker, RevertCommand, RevertEvent,
    remote, worker::commit,
};
use std::{fs, time::Duration};

#[test]
fn abort_revert_rejects_clean_state_without_discarding_edits() {
    let fixture = Fixture::new();
    let head = fixture.head();
    fixture.write("preserve this edit\n");

    let worker = RepositoryWorker::start(fixture.path.clone());
    worker
        .commands
        .send(Command::Revert(RevertCommand::PreviewAbort {
            operation: 1,
        }))
        .expect("request abort without a prepared revert");
    let Completion::Revert(RevertEvent::Preview(result)) = worker
        .completions
        .recv_timeout(Duration::from_secs(10))
        .expect("abort refusal")
    else {
        panic!("expected a revert preview result");
    };
    let Err(error) = result else {
        panic!("abort preview accepted without a session-owned revert");
    };
    assert_eq!(
        error.format_current_context().to_string(),
        "revert operation expired; only this session's active revert can be continued or aborted"
    );
    drop(worker);

    assert_eq!(fixture.head(), head);
    assert_eq!(fixture.staged_paths(), "");
    assert_eq!(
        git(&fixture.path, &["show", ":file.txt"]),
        "one\ntwo\nthree\n"
    );
    assert_eq!(
        fs::read(fixture.path.join("file.txt")).expect("read preserved edit"),
        b"preserve this edit\n"
    );
    for marker in ["REVERT_HEAD", "MERGE_MSG"] {
        assert!(
            !fixture
                .path
                .join(".git")
                .join(marker)
                .try_exists()
                .expect("check revert marker")
        );
    }
}

#[test]
fn fetch_and_push_use_configured_remote() {
    let fixture = Fixture::new();
    let remote_dir = tempfile::tempdir().expect("remote directory");
    let remote = remote_dir.path();
    git(
        remote,
        &[
            "init",
            "--bare",
            "--initial-branch=main",
            "--object-format=sha1",
            "--template=",
        ],
    );
    git(
        &fixture.path,
        &[
            "remote",
            "add",
            "origin",
            remote.to_str().expect("UTF-8 remote path"),
        ],
    );
    let (events, _receiver) = crossbeam_channel::unbounded();

    let branch = git(&fixture.path, &["symbolic-ref", "--short", "HEAD"]);
    let branch = branch.trim();
    remote::push::run(&fixture.path, &events).expect("push configured remote");
    let head = fixture.head();
    assert_eq!(
        git(
            remote,
            &["rev-parse", "--verify", &format!("refs/heads/{branch}")]
        )
        .trim(),
        head
    );

    // Push may already have populated the tracking ref. Make fetch prove it can recreate it.
    let tracking = format!("refs/remotes/origin/{branch}");
    git(&fixture.path, &["update-ref", "-d", &tracking]);
    let worker = RepositoryWorker::start(fixture.path.clone());
    worker
        .commands
        .send(Command::Operate(RemoteOperation::Fetch))
        .expect("request fetch");
    loop {
        let completion = worker
            .completions
            .recv_timeout(Duration::from_secs(10))
            .expect("fetch completion");
        if let Completion::OperationFinished {
            kind: OperationKind::Fetch,
            result,
        } = completion
        {
            result.expect("fetch configured remote");
            break;
        }
    }
    assert_eq!(
        git(&fixture.path, &["rev-parse", "--verify", &tracking]).trim(),
        head
    );
}

#[test]
fn commit_runs_hooks_in_order_and_accepts_message_mutation() {
    let fixture = Fixture::new();
    fixture.write("changed\ntwo\nthree\n");
    git(&fixture.path, &["add", "--", "file.txt"]);
    let marker = fixture.path.join(".git/hook-order");
    let marker_arg = marker
        .to_str()
        .expect("UTF-8 marker path")
        .replace('\'', "'\\''");
    install_hook(
        &fixture.path,
        "pre-commit",
        &format!("printf 'pre-output\\n'\nprintf 'pre\\n' >> '{marker_arg}'"),
    );
    install_hook(
        &fixture.path,
        "commit-msg",
        &format!("printf 'commit-msg\\n' >> '{marker_arg}'\nprintf '\\nfrom-hook\\n' >> \"$1\""),
    );
    install_hook(
        &fixture.path,
        "post-commit",
        &format!("printf 'post\\n' >> '{marker_arg}'"),
    );

    commit(&fixture.path, CommitKind::Normal, "subject").expect("commit with hooks");

    assert!(git(&fixture.path, &["log", "-1", "--format=%B", "HEAD"]).contains("from-hook"));
    assert_eq!(
        fs::read_to_string(marker).expect("hook order"),
        "pre\ncommit-msg\npost\n"
    );
}

#[test]
fn rejected_pre_commit_does_not_advance_head() {
    let fixture = Fixture::new();
    fixture.write("changed\ntwo\nthree\n");
    git(&fixture.path, &["add", "--", "file.txt"]);
    install_hook(
        &fixture.path,
        "pre-commit",
        "printf 'blocked\\n' >&2\nexit 1",
    );
    let before = fixture.head();

    let error =
        commit(&fixture.path, CommitKind::Normal, "subject").expect_err("hook rejects commit");

    assert!(error.to_string().contains("blocked"));
    assert_eq!(fixture.head(), before);
}
