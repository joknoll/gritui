mod branches;
mod log;
mod operations;
mod tracked_file;
mod worktree;

use super::{
    DiffKey, FileDiff, Mutation, RepositoryResult, revert, worker,
    worktree::{self as status_ops, StatusDiff, load_diff},
};
use crate::repository::{DiffLinePosition, DiffLineType};
use std::path::{Path, PathBuf};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Command as GitCommand, Stdio},
};
use tempfile::TempDir;

fn git_command(path: &Path) -> GitCommand {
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
fn git_stdout(command: &mut GitCommand) -> String {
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

struct Fixture {
    _temp: TempDir,
    path: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temporary repository");
        let path = temp.path();
        init_repo(path);
        let hooks = path.join(".git/hooks");
        fs::create_dir(&hooks).expect("create hook directory");
        for (key, value) in [
            ("user.name", "Test User"),
            ("user.email", "test@example.com"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", hooks.to_str().expect("UTF-8 hook path")),
        ] {
            git(path, &["config", "--local", key, value]);
        }
        fs::write(path.join("file.txt"), "one\ntwo\nthree\n").expect("write fixture");
        stage_and_commit(path, "file.txt", "initial");
        Self {
            path: path.to_path_buf(),
            _temp: temp,
        }
    }

    fn write(&self, content: &str) {
        fs::write(self.path.join("file.txt"), content).expect("write worktree file");
    }

    fn diff(&self, staged: bool) -> FileDiff {
        self.status_diff(staged).diff
    }

    fn status_diff(&self, staged: bool) -> StatusDiff {
        load_diff(
            &self.path,
            &DiffKey {
                path: "file.txt".into(),
                staged,
            },
        )
        .expect("file diff")
    }

    fn staged_paths(&self) -> String {
        git(
            &self.path,
            &["diff", "--cached", "--name-only", "--no-renames"],
        )
    }

    fn head(&self) -> String {
        git(&self.path, &["rev-parse", "--verify", "HEAD"])
            .trim()
            .to_owned()
    }
}

fn mutate(repo: &Path, mutation: Mutation) -> RepositoryResult<()> {
    let (_, targets) = status_ops::status(repo, 0, &mut revert::RevertWorker::default())?;
    worker::mutate(repo, mutation, Some((0, &targets)))
}

fn changed_line(diff: &FileDiff) -> DiffLinePosition {
    diff.hunks
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .find(|line| matches!(line.line_type, DiffLineType::Add | DiffLineType::Delete))
        .map(|line| line.position)
        .expect("changed diff line")
}

fn install_hook(root: &Path, name: &str, body: &str) {
    let path = root.join(".git/hooks").join(name);
    fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).expect("write hook");
    let mut permissions = fs::metadata(&path).expect("hook metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("make hook executable");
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
