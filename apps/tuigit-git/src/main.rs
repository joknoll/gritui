mod app;
mod config;
mod errors;
mod file_tree;
mod files;
mod history_graph;
mod repository;
mod runtime;
mod state;
mod terminal;
mod watcher;

use app::App;
use clap::Parser;
use config::Config;
use rootcause::{Report, prelude::ResultExt};
use state::UiState;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use thiserror::Error;

#[derive(Debug, Parser)]
#[command(name = "gritui", bin_name = "gritui", version, about)]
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
    #[cfg(feature = "grit-read")]
    #[error("experimental Grit reads do not support the {0} override")]
    RepositoryOverride(&'static str),
    #[error("loading configuration")]
    Config,
    #[error("loading UI state")]
    LoadState,
    #[error("saving UI state")]
    SaveState,
    #[error("running gritui")]
    Run,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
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

fn discover_worktree(path: &Path) -> Result<PathBuf, Report<AppError>> {
    #[cfg(feature = "grit-read")]
    let worktree = {
        // While writes use a different engine, do not accept overrides that can redirect one
        // engine to a different repository, index, or ref namespace than the other.
        if let Some(name) = repository::discovery::target_override() {
            return Err(Report::new(AppError::RepositoryOverride(name)));
        }
        repository::discovery::discover(path).map(|repo| repo.work_tree().map(Path::to_path_buf))
    };
    #[cfg(not(feature = "grit-read"))]
    let worktree =
        git2::Repository::discover(path).map(|repo| repo.workdir().map(Path::to_path_buf));

    worktree
        .context(AppError::Discover)
        .attach_with(|| path.display().to_string())?
        .ok_or_else(|| {
            Report::<AppError>::new(AppError::NoWorktree).attach(path.display().to_string())
        })
}
