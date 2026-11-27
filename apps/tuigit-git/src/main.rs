mod app;
mod config;
mod errors;
mod file_tree;
mod files;
mod history_graph;
mod repository;
#[path = "app/review/state.rs"]
mod review;
mod runtime;
mod state;
mod terminal;
mod watcher;

use app::App;
use clap::Parser;
use config::Config;
use git2::Repository;
use rootcause::{Report, prelude::ResultExt};
use state::UiState;
use std::path::PathBuf;
use std::process::ExitCode;
use thiserror::Error;

#[derive(Debug, Parser)]
#[command(name = "tuigit", version, about)]
struct Args {
    /// Repository or path within a repository.
    #[arg(default_value = ".")]
    repository: PathBuf,
}

#[derive(Debug, Error)]
enum AppError {
    #[error("discovering Git repository")]
    Discover,
    #[error("repository has no working tree")]
    NoWorktree,
    #[error("loading configuration")]
    Config,
    #[error("loading UI state")]
    LoadState,
    #[error("saving UI state")]
    SaveState,
    #[error("running tuigit")]
    Run,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:?}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Report<AppError>> {
    let args = Args::parse();
    let root = discover_worktree(&args.repository)?;
    let config = Config::load().context(AppError::Config)?;
    let state = UiState::load(config.status_pane_percent).context(AppError::LoadState)?;
    let mut app = App::new(
        root.clone(),
        state.view,
        state.status_pane_percent,
        config.editor,
        config.clipboard,
        std::time::Instant::now(),
    );

    let result = runtime::run(&mut app, root).context(AppError::Run);
    let saved = UiState {
        status_pane_percent: app.status_pane_percent,
        view: app.view,
    }
    .save()
    .context(AppError::SaveState);
    match (result, saved) {
        (Err(mut run), Err(save)) => {
            run.children_mut().push(save.into());
            Err(run)
        }
        (result, saved) => result.and(saved),
    }
}

fn discover_worktree(path: &std::path::Path) -> Result<PathBuf, Report<AppError>> {
    let repository = Repository::discover(path)
        .context(AppError::Discover)
        .attach_with(|| path.display().to_string())?;
    repository
        .workdir()
        .map(std::path::Path::to_path_buf)
        .ok_or_else(|| {
            Report::<AppError>::new(AppError::NoWorktree).attach(path.display().to_string())
        })
}
