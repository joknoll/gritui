mod harness;

use std::path::Path;

use asyncgit::{
    StatusItemType,
    sync::{self, RepoPath, StatusType},
};
use harness::Result;

fn main() -> Result<()> {
    harness::run("current", snapshot)
}

fn snapshot(root: &Path) -> Result<Vec<String>> {
    let repo_path = RepoPath::Path(root.to_path_buf());
    let mut rows = Vec::new();
    for (side, kind) in [
        ("worktree", StatusType::WorkingDir),
        ("index", StatusType::Stage),
    ] {
        for item in sync::get_status(&repo_path, kind, None)? {
            let letter = match item.status {
                StatusItemType::New => 'A',
                StatusItemType::Modified => 'M',
                StatusItemType::Deleted => 'D',
                StatusItemType::Renamed => 'R',
                StatusItemType::Typechange => 'T',
                StatusItemType::Conflicted => 'U',
            };
            rows.push(format!("{side}\t{letter}\t{}", item.path));
        }
    }

    // Mirror repository::renamed_paths, the extra libgit2 work in a status refresh.
    let repo = git2::Repository::discover(root)?;
    let index = repo.index()?;
    let head = repo.head().ok().and_then(|head| head.peel_to_tree().ok());
    let mut renames = Vec::new();
    for mut diff in [
        repo.diff_tree_to_index(head.as_ref(), Some(&index), None)?,
        repo.diff_index_to_workdir(Some(&index), None)?,
    ] {
        diff.find_similar(None)?;
        for delta in diff.deltas().filter(|d| d.status() == git2::Delta::Renamed) {
            let (Some(old), Some(new)) = (delta.old_file().path(), delta.new_file().path()) else {
                continue;
            };
            renames.push(format!("rename\t{}\t{}", old.display(), new.display()));
        }
    }
    renames.sort_unstable();
    renames.dedup();
    rows.extend(renames);
    Ok(rows)
}
