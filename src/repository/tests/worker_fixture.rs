//! A repository with one committed file and a worker-side mutation entry point.
use crate::{
    fixture::{git, init_repo, stage_and_commit},
    repository::{
        DiffKey, DiffLinePosition, DiffLineType, EditAction, FileDiff, FileEdit, Mutation,
        RepositoryError, RepositoryResult, SessionTarget, worker,
        worktree::{self as status_ops, StatusDiff, load_diff},
    },
};
use rootcause::prelude::ResultExt;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

pub(super) struct Fixture {
    _temp: TempDir,
    pub(super) path: PathBuf,
    pub(super) target: SessionTarget,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let temp = tempfile::tempdir().expect("temporary repository");
        let path = temp.path();
        init_repo(path);
        let hooks = path.join(".git/hooks");
        fs::create_dir(&hooks).expect("create hook directory");
        // Grit commits in-process and reads the user's global config, which the fixture's Git
        // environment does not reach.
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
            target: SessionTarget::discover(path).expect("discover fixture"),
            _temp: temp,
        }
    }

    pub(super) fn write(&self, content: &str) {
        fs::write(self.path.join("file.txt"), content).expect("write worktree file");
    }

    pub(super) fn diff(&self, staged: bool) -> FileDiff {
        self.status_diff(staged).diff
    }

    pub(super) fn status_diff(&self, staged: bool) -> StatusDiff {
        load_diff(
            &self.target,
            &DiffKey {
                path: "file.txt".into(),
                staged,
            },
        )
        .expect("file diff")
    }

    pub(super) fn staged_paths(&self) -> String {
        git(
            &self.path,
            &["diff", "--cached", "--name-only", "--no-renames"],
        )
    }

    pub(super) fn head(&self) -> String {
        git(&self.path, &["rev-parse", "--verify", "HEAD"])
            .trim()
            .to_owned()
    }
}

pub(super) fn mutate(repo: &Path, mutation: Mutation) -> RepositoryResult<()> {
    let target =
        SessionTarget::discover(repo).context(RepositoryError::Operation("discovering fixture"))?;
    let (_, targets) = status_ops::status(&target, 0)?;
    worker::mutate(&target, mutation, Some((0, &targets)))
}

/// An exact edit of `path` as Status sends it.
pub(super) fn edit(path: &str, action: EditAction) -> Mutation {
    Mutation::Edit(FileEdit {
        path: path.into(),
        action,
    })
}

pub(super) fn changed_line(diff: &FileDiff) -> DiffLinePosition {
    diff.hunks
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .find(|line| matches!(line.line_type, DiffLineType::Add | DiffLineType::Delete))
        .map(|line| line.position)
        .expect("changed diff line")
}

pub(super) fn install_hook(root: &Path, name: &str, body: &str) {
    let path = root.join(".git/hooks").join(name);
    fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).expect("write hook");
    let mut permissions = fs::metadata(&path).expect("hook metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("make hook executable");
}
