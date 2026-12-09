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
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "gritui", bin_name = "gritui", version, about)]
struct Args {
    /// Repository or path within a repository.
    #[arg(default_value = ".")]
    repository: PathBuf,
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

/// `main` prints this report after terminal is restored.
fn run() -> Result<(), Report<&'static str>> {
    let args = Args::parse();
    let target = SessionTarget::discover(&args.repository)
        .context("discovering Git repository")
        .attach_with(|| args.repository.display().to_string())?;
    let config = Config::load().context("loading configuration")?;
    let state = Preferences::load().context("loading UI state")?;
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

    let result = runtime::run(&mut app, target).context("running gritui");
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
    .context("saving UI state");
    match (result, saved) {
        (Err(mut run), Err(save)) => {
            run.children_mut().push(save.into());
            Err(run)
        }
        (result, saved) => result.and(saved),
    }
}
