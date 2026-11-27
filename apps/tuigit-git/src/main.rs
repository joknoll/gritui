#![forbid(unsafe_code)]

mod app;
mod config;
mod file_tree;
mod files;
mod history_graph;
mod repository;
mod review;
mod runtime;
mod state;
mod terminal;
mod watcher;

use anyhow::{Context, Result, bail};
use app::App;
use clap::Parser;
use config::Config;
use git2::Repository;
use state::UiState;
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(name = "tuigit", version, about)]
struct Args {
    /// Repository or path within a repository.
    #[arg(default_value = ".")]
    repository: PathBuf,
}

fn main() -> Result<()> {
    asyncgit::register_tracing_logging();
    let args = Args::parse();
    let root = discover_worktree(&args.repository)?;
    let config = Config::load().context("loading configuration")?;
    let state = UiState::load(config.status_pane_percent).context("loading UI state")?;
    let mut app = App::new(
        root,
        state.view,
        state.status_pane_percent,
        config.editor,
        config.clipboard,
    );

    let result = runtime::run(&mut app);
    UiState {
        status_pane_percent: app.status_pane_percent,
        view: app.view,
    }
    .save()
    .context("saving UI state")?;
    result
}

fn discover_worktree(path: &std::path::Path) -> Result<PathBuf> {
    let repository = Repository::discover(path)
        .with_context(|| format!("discovering Git repository from {}", path.display()))?;
    if repository.is_bare() {
        bail!("bare repositories have no working tree");
    }
    repository
        .workdir()
        .map(std::path::Path::to_path_buf)
        .context("repository has no working tree")
}
