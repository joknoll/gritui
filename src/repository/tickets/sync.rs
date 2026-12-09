//! `ti sync` as remote operation: pulls, then pushes ticket metadata of git-meta remote.
use std::{
    ffi::OsStr,
    io::{BufRead as _, BufReader, Read},
    path::Path,
    process::{Command, Output, Stdio},
    thread,
};

use crossbeam_channel::Sender;
use grit_lib::repo::Repository;
use rootcause::prelude::ResultExt;

use super::{
    RepositoryError, RepositoryResult, SessionTarget, fail, local, namespace,
    write::{READ_ONLY, TI, failed, not_started, ti_command},
};
use crate::repository::{Completion, remote::report_progress};

const READ_REMOTES: RepositoryError = RepositoryError::Operation("reading git-meta remote config");

pub(in crate::repository) fn sync(
    target: &SessionTarget,
    completions: &Sender<Completion>,
) -> RepositoryResult<()> {
    run(target, completions, OsStr::new(TI))
}

fn run(
    target: &SessionTarget,
    completions: &Sender<Completion>,
    ti: &OsStr,
) -> RepositoryResult<()> {
    let repo = target
        .open()
        .context(RepositoryError::Operation("opening ticket repository"))?;
    if !local::initialized(&repo)? {
        return Err(fail(READ_ONLY));
    }
    let remote = meta_remote(&repo)?;
    let reference = format!("refs/{}/main", namespace(&repo)?);
    let worktree = target.worktree();
    // TODO(ti): Drop once `ti sync` handles remote without this ref; its pull fails there.
    if !has_ref(worktree, &remote, &reference, completions)? {
        report_progress(
            completions,
            format_args!("{remote} has no {reference}; pushing empty start commit"),
        );
        seed(worktree, &remote, &reference, completions)?;
    }

    let mut child = ti_command(ti, worktree)
        .args(["sync", "-r", &remote])
        // For `git` that `ti` runs, as in `git` below.
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(not_started)?;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let stderr = thread::scope(|scope| {
        let stderr = scope.spawn(move || report_lines(stderr, completions));
        report_lines(stdout, completions);
        stderr.join().unwrap_or_default()
    });
    let status = child
        .wait()
        .context(RepositoryError::Operation("running ti"))?;
    if !status.success() {
        return Err(failed(status, &stderr));
    }
    Ok(())
}

/// Remote `ti sync` picks: first git-meta remote, else `origin`, else first remote.
fn meta_remote(repo: &Repository) -> RepositoryResult<String> {
    let remotes = repo.remotes().list().context(READ_REMOTES)?;
    for remote in &remotes {
        let key = format!("remote.{remote}.meta");
        if repo.config().get_bool(&key).context(READ_REMOTES)? == Some(true) {
            return Ok(remote.clone());
        }
    }
    remotes
        .iter()
        .find(|remote| *remote == "origin")
        .or_else(|| remotes.first())
        .cloned()
        .ok_or_else(|| fail("no remote to sync tickets with"))
}

fn has_ref(
    worktree: &Path,
    remote: &str,
    reference: &str,
    completions: &Sender<Completion>,
) -> RepositoryResult<bool> {
    const OPERATION: &str = "looking for ticket metadata on the remote";
    let output = git(
        worktree,
        &["ls-remote", "--exit-code", remote, reference],
        completions,
    )?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(2) => Ok(false),
        _ => Err(git_failed(OPERATION, &output)),
    }
}

/// Pushes commit of empty tree to `reference`, which `ti sync` can pull and then push onto.
fn seed(
    worktree: &Path,
    remote: &str,
    reference: &str,
    completions: &Sender<Completion>,
) -> RepositoryResult<()> {
    const OPERATION: &str = "pushing empty start commit for ticket metadata";
    let step = |args: &[&str]| {
        let output = git(worktree, args, completions)?;
        if !output.status.success() {
            return Err(git_failed(OPERATION, &output));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let tree = step(&["mktree"])?;
    let commit = step(&["commit-tree", &tree, "-m", "Start ticket metadata"])?;
    step(&["push", remote, &format!("{commit}:{reference}")])?;
    Ok(())
}

/// Runs `git` in worktree and reports its stderr to operation log.
fn git(
    worktree: &Path,
    args: &[&str],
    completions: &Sender<Completion>,
) -> RepositoryResult<Output> {
    let output = Command::new("git")
        .args(args)
        .current_dir(worktree)
        .stdin(Stdio::null())
        // Credential prompt would take over GritUI's terminal.
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .context(RepositoryError::Operation("running git"))?;
    for line in String::from_utf8_lossy(&output.stderr).lines() {
        report_progress(completions, line);
    }
    Ok(output)
}

fn git_failed(operation: &'static str, output: &Output) -> rootcause::Report<RepositoryError> {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let message = stderr.trim();
    let message = if message.is_empty() {
        output.status.to_string()
    } else {
        message.to_owned()
    };
    fail(operation).attach(message)
}

/// Reports each line to operation log as it arrives; returns all of it.
fn report_lines(reader: Option<impl Read>, completions: &Sender<Completion>) -> Vec<u8> {
    let mut read = Vec::new();
    let Some(reader) = reader else {
        return read;
    };
    for line in BufReader::new(reader).split(b'\n') {
        let Ok(line) = line else {
            break;
        };
        report_progress(completions, String::from_utf8_lossy(&line));
        read.extend(line);
        read.push(b'\n');
    }
    read
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt as _, path::PathBuf};

    use crossbeam_channel::unbounded;

    use super::*;
    use crate::{
        fixture::{git as fixture_git, init_repo},
        repository::tickets::write::tests::create_store,
    };

    /// Repository with local store whose `origin` is empty bare repository, and stand-in
    /// `ti` that records its arguments.
    struct Fixture {
        _dir: tempfile::TempDir,
        target: SessionTarget,
        remote: PathBuf,
        ti: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("fixture directory");
            let remote = dir.path().join("remote.git");
            fixture_git(
                dir.path(),
                &["init", "--bare", "--initial-branch=main", "remote.git"],
            );
            let repo = dir.path().join("repo");
            fs::create_dir(&repo).expect("create repository");
            init_repo(&repo);
            for (key, value) in [("user.name", "Me"), ("user.email", "me@example.com")] {
                fixture_git(&repo, &["config", key, value]);
            }
            let url = remote.display().to_string();
            fixture_git(&repo, &["remote", "add", "origin", &url]);
            fixture_git(&repo, &["config", "remote.origin.meta", "true"]);
            create_store(&repo.join(".git/git-meta.sqlite"));
            let ti = dir.path().join("ti");
            fs::write(
                &ti,
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.args\"\necho Done.\n",
            )
            .expect("write stand-in ti");
            fs::set_permissions(&ti, fs::Permissions::from_mode(0o755))
                .expect("make ti executable");
            let target = SessionTarget::discover(&repo).expect("discover repository");
            Self {
                _dir: dir,
                target,
                remote,
                ti,
            }
        }

        /// Runs sync; returns operation log.
        fn sync(&self) -> String {
            let (completions, log) = unbounded();
            run(&self.target, &completions, self.ti.as_os_str()).expect("sync");
            log.try_iter()
                .filter_map(|completion| match completion {
                    Completion::OperationOutput(bytes) => String::from_utf8(bytes).ok(),
                    _ => None,
                })
                .collect()
        }

        fn ls_remote(&self) -> String {
            fixture_git(&self.remote, &["ls-remote", "."])
        }

        fn ti_args(&self) -> String {
            fs::read_to_string(self.ti.with_extension("args")).expect("ti ran")
        }
    }

    #[test]
    fn first_sync_seeds_the_remote_with_an_empty_commit_then_runs_ti_sync() {
        let fixture = Fixture::new();
        let log = fixture.sync();
        let seeded = fixture.ls_remote();
        assert!(seeded.ends_with("\trefs/meta/main\n"), "{seeded}");
        assert_eq!(
            fixture_git(&fixture.remote, &["ls-tree", "refs/meta/main"]),
            "",
            "empty tree"
        );
        assert!(log.contains("pushing empty start commit"), "{log}");
        assert!(log.ends_with("Done.\n"), "{log}");
        assert_eq!(fixture.ti_args(), "sync\n-r\norigin\n");

        fs::remove_file(fixture.ti.with_extension("args")).expect("clear ti args");
        let log = fixture.sync();
        assert_eq!(fixture.ls_remote(), seeded, "no second seed");
        assert!(!log.contains("start commit"), "{log}");
        assert_eq!(fixture.ti_args(), "sync\n-r\norigin\n");
    }
}
