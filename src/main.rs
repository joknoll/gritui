mod app;
mod config;
#[cfg(test)]
mod fixture;
mod highlight;
mod paths;
mod preferences;
mod report;
mod repository;
mod runtime;

use app::{App, Settings};
use clap::Parser;
use config::{Config, DEFAULT_CLIPBOARD};
use preferences::Preferences;
use repository::SessionTarget;
use rootcause::{Report, prelude::ResultExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use thiserror::Error;

#[derive(Parser)]
#[command(name = "gritui", bin_name = "gritui", version, about)]
struct Args {
    /// Repository or path within a repository.
    #[arg(default_value = ".")]
    repository: PathBuf,
}

/// What `main` reports after terminal is restored; everything below it is context.
#[derive(Debug, Error)]
enum FatalError {
    #[error("discovering Git repository")]
    Discover,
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
    let target = discover_target(&args.repository)?;
    let config = Config::load().context(FatalError::Config)?;
    let state = Preferences::load().context(FatalError::LoadState)?;
    let settings = Settings {
        root: target.worktree().to_path_buf(),
        clipboard: config
            .clipboard
            .unwrap_or_else(|| DEFAULT_CLIPBOARD.to_owned()),
        editor: config.editor,
        status_pane_percent: state
            .status_pane_percent
            .unwrap_or(config.status_pane_percent),
    };
    let mut app = App::new(settings, state.view, std::time::Instant::now());
    let started = app.settings.status_pane_percent;

    let result = runtime::run(&mut app, target).context(FatalError::Run);
    let ended = app.settings.status_pane_percent;
    let saved = Preferences {
        // Unresized pane keeps loaded value, so configured width still applies while unset.
        status_pane_percent: if ended == started {
            state.status_pane_percent
        } else {
            Some(ended)
        },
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

fn discover_target(path: &Path) -> Result<SessionTarget, Report<FatalError>> {
    SessionTarget::discover(path)
        .context(FatalError::Discover)
        .attach_with(|| path.display().to_string())
}
