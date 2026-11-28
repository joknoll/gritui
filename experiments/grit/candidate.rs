mod harness;

use std::path::Path;

use grit_lib::{
    config::environment::RepositoryOptions,
    porcelain::status::{RenameDetection, StatusOptions, UntrackedMode},
    progress::{CancelToken, NullProgress},
    repo::Repository,
};
use harness::Result;

fn main() -> Result<()> {
    harness::run("grit", snapshot)
}

fn snapshot(root: &Path) -> Result<Vec<String>> {
    let repo = Repository::discover(Some(root), &RepositoryOptions::empty())?;
    // Match the fixture's status settings, without index writes or rewrite recovery.
    let options = StatusOptions {
        untracked: UntrackedMode::All,
        renames: Some(RenameDetection {
            threshold: 50,
            copies: false,
        }),
        ahead_behind: false,
        write_index: false,
        ..StatusOptions::default()
    };
    let model = repo
        .status()
        .run(&options, &mut NullProgress, &CancelToken::never())?;
    let mut rows = Vec::new();
    for (side, entries) in [("worktree", &model.unstaged), ("index", &model.staged)] {
        for entry in entries {
            rows.push(format!(
                "{side}\t{}\t{}",
                entry.status.letter(),
                entry.path()
            ));
        }
    }
    for path in model.untracked {
        rows.push(format!("worktree\tA\t{path}"));
    }
    Ok(rows)
}
