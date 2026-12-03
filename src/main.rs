mod app;
mod config;
mod error_summary;
#[cfg(test)]
mod git_fixture;
mod highlight;
mod path_label;
mod path_tree;
mod repository;
mod runtime;
mod terminal;
mod ui_state;
mod watcher;

use app::{App, Settings};
use clap::Parser;
use config::{Config, DEFAULT_CLIPBOARD};
use rootcause::{Report, prelude::ResultExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use thiserror::Error;
use ui_state::UiState;

#[derive(Parser)]
#[command(name = "gritui", bin_name = "gritui", version, about)]
struct Args {
    /// Repository or path within a repository.
    #[arg(default_value = ".")]
    repository: PathBuf,
}

/// What `main` reports after the terminal is restored; everything below it is context.
#[derive(Debug, Error)]
enum FatalError {
    #[error("discovering Git repository")]
    Discover,
    #[error("repository has no working tree")]
    NoWorktree,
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

fn run() -> Result<(), Report<FatalError>> {
    let args = Args::parse();
    let root = discover_worktree(&args.repository)?;
    let config = Config::load().context(FatalError::Config)?;
    let state = UiState::load().context(FatalError::LoadState)?;
    let settings = Settings {
        root: root.clone(),
        clipboard: config
            .clipboard
            .unwrap_or_else(|| DEFAULT_CLIPBOARD.to_owned()),
        editor: config.editor,
        status_pane_percent: state
            .status_pane_percent
            .unwrap_or(config.status_pane_percent),
    };
    let mut app = App::new(settings, state.view, std::time::Instant::now());

    let result = runtime::run(&mut app, root).context(FatalError::Run);
    let saved = UiState {
        status_pane_percent: Some(app.settings.status_pane_percent),
        view: app.view,
    }
    .save()
    .context(FatalError::SaveState);
    match (result, saved) {
        (Err(mut run), Err(save)) => {
            run.children_mut().push(save.into());
            Err(run)
        }
        (result, saved) => result.and(saved),
    }
}

fn discover_worktree(path: &Path) -> Result<PathBuf, Report<FatalError>> {
    // All workers reopen the repository from the resolved worktree. Keep target
    // overrides from redirecting one of those opens away from that worktree.
    if let Some(name) = repository::discovery::target_override() {
        return Err(Report::new(FatalError::RepositoryOverride(name)));
    }
    let repository = repository::discovery::discover(path)
        .context(FatalError::Discover)
        .attach_with(|| path.display().to_string())?;
    let Some(worktree) = repository.work_tree() else {
        return Err(
            Report::<FatalError>::new(FatalError::NoWorktree).attach(path.display().to_string())
        );
    };
    Ok(worktree.to_path_buf())
}
