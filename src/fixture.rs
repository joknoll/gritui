//! Throwaway Git repositories for tests, driven by the `git` CLI as the reference.
use std::{
    path::Path,
    process::{Command as GitCommand, Stdio},
};

pub(crate) fn git_command(path: &Path) -> GitCommand {
    let mut command = GitCommand::new("git");
    command
        .current_dir(path)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    command
}

#[track_caller]
pub(crate) fn git_stdout(command: &mut GitCommand) -> String {
    let output = command.output().expect("run Git fixture command");
    assert!(
        output.status.success(),
        "{command:?} failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("Git fixture output")
}

#[track_caller]
pub(crate) fn git(path: &Path, args: &[&str]) -> String {
    git_stdout(git_command(path).args(args))
}

#[track_caller]
pub(crate) fn init_repo(path: &Path) {
    git(
        path,
        &[
            "init",
            "--initial-branch=main",
            "--object-format=sha1",
            "--template=",
        ],
    );
}

#[track_caller]
pub(crate) fn stage_and_commit(path: &Path, file: &str, message: &str) {
    git(path, &["add", "--", file]);
    git(
        path,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            message,
        ],
    );
}

#[track_caller]
pub(crate) fn history_commit(path: &Path, tree: &str, time: i64, parents: &[&str]) -> String {
    let date = format!("@{time} +0000");
    let mut command = git_command(path);
    command
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            tree,
            "-m",
            &format!("commit {time}"),
        ]);
    for parent in parents {
        command.args(["-p", parent]);
    }
    git_stdout(&mut command).trim().to_owned()
}
