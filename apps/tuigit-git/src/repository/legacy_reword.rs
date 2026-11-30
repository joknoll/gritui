use asyncgit::sync::RepoPath;
use rootcause::prelude::ResultExt;

use super::{RepositoryError, RepositoryResult};

pub(super) struct PendingReword {
    repo: RepoPath,
    id: String,
    message: String,
}

impl PendingReword {
    pub(super) fn prepare(
        repo: &RepoPath,
        id: String,
        message: String,
    ) -> RepositoryResult<(Self, String)> {
        reword(repo, &id, &message, true)
            .context(RepositoryError::Operation("checking history reword"))
            .attach_with(|| id.clone())?;
        Ok((
            Self {
                repo: repo.clone(),
                id,
                message,
            },
            "Dry run succeeded. Reword this commit and rewrite its descendants?".into(),
        ))
    }

    pub(super) fn apply(self) -> RepositoryResult<String> {
        reword(&self.repo, &self.id, &self.message, false)
            .context(RepositoryError::Operation("rewriting commit message"))
            .attach_with(|| self.id.clone())?;
        Ok(self.id)
    }
}

fn reword(repo: &RepoPath, id: &str, message: &str, dry_run: bool) -> asyncgit::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let generic = |message| asyncgit::Error::Generic(message);
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| generic(error.to_string()))?
        .as_nanos();
    let directory = std::env::temp_dir();
    let message_path = directory.join(format!(
        "tuigit-git-reword-{}-{nonce}.txt",
        std::process::id()
    ));
    let editor_path = directory.join(format!(
        "tuigit-git-reword-{}-{nonce}.sh",
        std::process::id()
    ));
    let write_result = (|| {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&message_path)
            .and_then(|mut file| file.write_all(message.as_bytes()))
            .map_err(|error| generic(format!("writing reword message: {error}")))?;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&editor_path)
            .and_then(|mut file| {
                file.write_all(b"#!/bin/sh\ncp -- \"$TUIGIT_GIT_REWORD_MESSAGE\" \"$1\"\n")
            })
            .map_err(|error| generic(format!("writing reword editor: {error}")))?;

        let mut command = std::process::Command::new("git");
        command
            .current_dir(repo.gitpath())
            .args(["history", "reword", id, "--update-refs=head"])
            .env("GIT_EDITOR", &editor_path)
            .env("TUIGIT_GIT_REWORD_MESSAGE", &message_path);
        if dry_run {
            command.arg("--dry-run");
        }
        let output = command
            .output()
            .map_err(|error| generic(format!("starting git history reword: {error}")))?;
        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(generic(if detail.is_empty() {
                format!("git history reword exited with {}", output.status)
            } else {
                format!("git history reword: {detail}")
            }));
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(message_path);
    let _ = std::fs::remove_file(editor_path);
    write_result
}
