use super::worker_fixture::{Fixture, install_hook};
use crate::fixture::git;
use crate::repository::RemoteOperation;
use crate::repository::{
    Command, CommitKind, Completion, OperationKind, RepositoryWorker, remote, worker::commit,
};
use std::{fs, time::Duration};

#[test]
fn reword_applies_only_the_preview_matching_its_request_revision() {
    let fixture = Fixture::new();
    let original = fixture.head();
    let worker = RepositoryWorker::start(fixture.target.clone());
    let request = |command| {
        worker.commands.send(command).expect("queue reword command");
        worker
            .completions
            .recv_timeout(Duration::from_secs(10))
            .expect("reword completion")
    };

    let preview = request(Command::PrepareReword {
        revision: 42,
        id: original.clone(),
        message: "updated message".into(),
    });
    let short = original
        .get(..8)
        .expect("Git returned a hexadecimal object ID");
    assert!(matches!(preview, Completion::RewordPrepared {
        revision: 42,
        result: Ok(prompt),
    } if prompt.contains(short)));

    let receipt = super::super::WriteReceipt::default()
        .next()
        .expect("receipt");
    let stale = request(Command::ApplyReword {
        receipt,
        preview: 41,
    });
    assert!(matches!(stale, Completion::Mutation { result: Err(_), .. }));
    assert_eq!(fixture.head(), original);

    let approved = request(Command::ApplyReword {
        receipt,
        preview: 42,
    });
    assert!(matches!(approved, Completion::Mutation {
        result: Ok(super::super::MutationOutcome::Reworded(id)),
        ..
    } if id == original));
    assert_eq!(
        git(&fixture.path, &["log", "-1", "--format=%s"]).trim(),
        "updated message"
    );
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
    remote::push::run(&fixture.target, &events).expect("push configured remote");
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
    let worker = RepositoryWorker::start(fixture.target.clone());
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

    commit(&fixture.target, CommitKind::Normal, "subject").expect("commit with hooks");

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
        commit(&fixture.target, CommitKind::Normal, "subject").expect_err("hook rejects commit");

    assert!(error.to_string().contains("blocked"));
    assert_eq!(fixture.head(), before);
}
