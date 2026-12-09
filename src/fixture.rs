//! Throwaway Git repositories for tests, driven by the `git` CLI as the reference.
use std::{
    fmt::Write as _,
    io::Write as _,
    ops::Range,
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

/// Identity and signing settings so fixture commits work without user configuration.
const COMMIT_CONFIG: [&str; 6] = [
    "-c",
    "user.name=Test",
    "-c",
    "user.email=test@example.com",
    "-c",
    "commit.gpgsign=false",
];

#[track_caller]
fn stdout_bytes(command: &mut GitCommand) -> Vec<u8> {
    let output = command.output().expect("run Git fixture command");
    assert!(
        output.status.success(),
        "{command:?} failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[track_caller]
pub(crate) fn git_stdout(command: &mut GitCommand) -> String {
    String::from_utf8(stdout_bytes(command)).expect("Git fixture output")
}

#[track_caller]
pub(crate) fn git(path: &Path, args: &[&str]) -> String {
    git_stdout(git_command(path).args(args))
}

/// Run Git in `path` and return its raw output, for paths and blobs that need not be UTF-8.
#[track_caller]
pub(crate) fn git_bytes(path: &Path, args: &[&str]) -> Vec<u8> {
    stdout_bytes(git_command(path).args(args))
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
    git_stdout(
        git_command(path)
            .args(COMMIT_CONFIG)
            .args(["commit", "-m", message]),
    );
}

#[track_caller]
pub(crate) fn history_commit(path: &Path, tree: &str, time: i64, parents: &[&str]) -> String {
    let date = format!("@{time} +0000");
    let mut command = git_command(path);
    command
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .args(COMMIT_CONFIG)
        .args(["commit-tree", tree, "-m", &format!("commit {time}")]);
    for parent in parents {
        command.args(["-p", parent]);
    }
    git_stdout(&mut command).trim().to_owned()
}

/// Commits an empty tree at each of `times`, each on the one before and the first on `parent`,
/// with one `git fast-import`. Moves `refs/heads/main` to the newest and returns the ids, oldest
/// first.
#[track_caller]
pub(crate) fn linear_history(path: &Path, parent: Option<&str>, times: Range<i64>) -> Vec<String> {
    let mut stream = String::new();
    let marks = 1..=times.end.saturating_sub(times.start);
    for (mark, time) in marks.clone().zip(times) {
        let message = format!("commit {time}\n");
        let length = message.len();
        writeln!(stream, "commit refs/heads/main\nmark :{mark}").expect("write commit");
        writeln!(stream, "committer Test <test@example.com> {time} +0000").expect("write date");
        write!(stream, "data {length}\n{message}").expect("write message");
        if let Some(parent) = parent.filter(|_| mark == 1) {
            writeln!(stream, "from {parent}").expect("write parent");
        }
    }
    // Ids are printed while the requests are still being written, so they must fit the pipe
    // buffer: about 1,500 commits.
    for mark in marks {
        writeln!(stream, "get-mark :{mark}").expect("write mark request");
    }
    let mut child = git_command(path)
        .args(["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start git fast-import");
    child
        .stdin
        .take()
        .expect("fast-import input")
        .write_all(stream.as_bytes())
        .expect("write fast-import stream");
    let output = child.wait_with_output().expect("run git fast-import");
    assert!(
        output.status.success(),
        "git fast-import failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("fast-import marks")
        .lines()
        .map(str::to_owned)
        .collect()
}
