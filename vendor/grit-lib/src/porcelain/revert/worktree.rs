//! Forward and rollback writes for a set of exact, regular revert paths.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::error::{Error, Result};
use crate::objects::{FileMode, ObjectId, ObjectKind};
use crate::progress::{poll_cancel, CancelToken, ProgressSink};
use crate::repo::Repository;
use crate::repo_relpath::worktree_abs;
use crate::worktree::WorktreeError;

use super::{missing, path_refusal};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DiskFile {
    pub(super) oid: ObjectId,
    pub(super) mode: FileMode,
    pub(super) permissions: fs::Permissions,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl DiskFile {
    pub(super) fn permissions_for(&self, mode: FileMode) -> fs::Permissions {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = self.permissions.clone();
            if mode != self.mode {
                let bits = permissions.mode();
                let executable = if mode == FileMode::EXECUTABLE {
                    ((bits & 0o444) >> 2) | 0o100
                } else {
                    0
                };
                permissions.set_mode((bits & !0o111) | executable);
            }
            permissions
        }
        #[cfg(not(unix))]
        {
            let _ = mode;
            self.permissions.clone()
        }
    }

    fn new(oid: ObjectId, metadata: &fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        #[cfg(unix)]
        let executable = metadata.mode() & 0o100 != 0;
        #[cfg(not(unix))]
        let executable = false;
        Self {
            oid,
            mode: if executable {
                FileMode::EXECUTABLE
            } else {
                FileMode::REGULAR
            },
            permissions: metadata.permissions(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            identity: (metadata.dev(), metadata.ino()),
        }
    }
}

pub(super) struct WriteFile {
    pub(super) bytes: Vec<u8>,
    pub(super) mode: FileMode,
    pub(super) permissions: Option<fs::Permissions>,
}

fn verify_parents(root: &Path, rel: &str, absolute: &Path) -> Result<()> {
    let mut parents: Vec<_> = absolute
        .ancestors()
        .skip(1)
        .take_while(|p| *p != root)
        .collect();
    while let Some(parent) = parents.pop() {
        match fs::symlink_metadata(parent) {
            Ok(m) if m.is_dir() => {
                if !missing(&parent.join(".git"))? {
                    return Err(path_refusal(rel, "nested repository obstructs revert"));
                }
            }
            Ok(_) => return Err(path_refusal(rel, "non-directory parent obstructs revert")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

pub(super) fn disk_file(repo: &Repository, root: &Path, rel: &str) -> Result<Option<DiskFile>> {
    let absolute = worktree_abs(root, rel);
    verify_parents(root, rel, &absolute)?;
    read_disk_file(repo, rel, &absolute)
}

fn read_disk_file(repo: &Repository, rel: &str, absolute: &Path) -> Result<Option<DiskFile>> {
    let meta = match fs::symlink_metadata(absolute) {
        Ok(m) if m.is_file() => m,
        Ok(_) => return Err(path_refusal(rel, "non-regular file obstructs revert")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 || meta.mode() & 0o7000 != 0 {
            return Err(path_refusal(
                rel,
                "hard-linked file or special permissions obstruct revert",
            ));
        }
    }
    let oid = repo.odb().hash(ObjectKind::Blob, &fs::read(absolute)?)?;
    if !super::super::staging::same_worktree_metadata(&meta, &fs::symlink_metadata(absolute)?) {
        return Err(path_refusal(rel, "file changed while reading it"));
    }
    Ok(Some(DiskFile::new(oid, &meta)))
}

struct Applied {
    rel: String,
    path: PathBuf,
    scratch: tempfile::TempDir,
    backed_up: bool,
    output: Option<DiskFile>,
}

impl Applied {
    fn install(
        &mut self,
        repo: &Repository,
        root: &Path,
        expected: Option<DiskFile>,
        output: Option<WriteFile>,
    ) -> Result<()> {
        let staging = self.scratch.path().join("output");
        let receipt = if let Some(output) = output {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(if output.mode == FileMode::EXECUTABLE {
                    0o777
                } else {
                    0o666
                });
            }
            let mut file = options.open(&staging)?;
            file.write_all(&output.bytes)?;
            if let Some(permissions) = output.permissions {
                file.set_permissions(permissions)?;
            }
            let oid = repo.odb().hash(ObjectKind::Blob, &output.bytes)?;
            Some(DiskFile::new(oid, &file.metadata()?))
        } else {
            None
        };
        if disk_file(repo, root, &self.rel)? != expected {
            return Err(path_refusal(
                &self.rel,
                "working file changed during revert",
            ));
        }
        if expected.is_some() {
            let backup = self.scratch.path().join("original");
            fs::rename(&self.path, &backup)?;
            self.backed_up = true;
            if read_disk_file(repo, &self.rel, &backup)? != expected {
                return Err(path_refusal(
                    &self.rel,
                    "working file changed during revert",
                ));
            }
        }
        if let Some(receipt) = receipt {
            // Publish a complete file without replacing a path that appeared after the check.
            fs::hard_link(&staging, &self.path)?;
            self.output = Some(receipt);
            fs::remove_file(staging)?;
        }
        Ok(())
    }

    fn rollback(&self, repo: &Repository, root: &Path) -> Result<()> {
        if self.backed_up || self.output.is_some() {
            verify_parents(root, &self.rel, &self.path)?;
        }
        if let Some(output) = &self.output {
            if disk_file(repo, root, &self.rel)?.as_ref() != Some(output) {
                return Err(path_refusal(
                    &self.rel,
                    "file changed after revert wrote it",
                ));
            }
            fs::remove_file(&self.path)?;
        }
        if self.backed_up {
            // The original stays in the recovery directory if the destination is now occupied.
            fs::hard_link(self.scratch.path().join("original"), &self.path)?;
        }
        Ok(())
    }
}

pub(super) fn apply_files(
    repo: &Repository,
    root: &Path,
    writes: BTreeMap<String, (Option<DiskFile>, Option<WriteFile>)>,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
    finish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut applied = Vec::new();
    let result = (|| {
        for (rel, (expected, output)) in writes {
            poll_cancel(progress, cancel)?;
            if expected.is_none() && output.is_none() {
                continue;
            }
            let path = worktree_abs(root, &rel);
            verify_parents(root, &rel, &path)?;
            let parent = path
                .parent()
                .ok_or_else(|| path_refusal(&rel, "invalid worktree path"))?;
            fs::create_dir_all(parent)?;
            let scratch = tempfile::Builder::new()
                .prefix(".grit-revert-")
                .tempdir_in(parent)?;
            let mut file = Applied {
                rel,
                path,
                scratch,
                backed_up: false,
                output: None,
            };
            let installed = file.install(repo, root, expected, output);
            applied.push(file);
            installed?;
        }
        poll_cancel(progress, cancel)?;
        finish()
    })();
    let Err(error) = result else {
        return result;
    };
    let mut unrestored = Vec::new();
    for file in applied.into_iter().rev() {
        if file.rollback(repo, root).is_err() {
            let recovery = file.scratch.keep();
            unrestored.push(format!("{} (recovery: {})", file.rel, recovery.display()));
        }
    }
    if unrestored.is_empty() {
        return Err(error);
    }
    Err(Error::Worktree(WorktreeError::CheckoutRollbackIncomplete {
        source: crate::error::ErrorSummary::from(error),
        unrestored,
    }))
}
