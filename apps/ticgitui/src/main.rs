mod app;
mod board;
mod input;
mod runtime;
mod store;
mod terminal;
mod ticket;
mod view;

use std::{path::PathBuf, process::ExitCode};

use rootcause::prelude::ResultExt;

use crate::runtime::{RunError, RunResult};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:?}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> RunResult<()> {
    let cwd = match std::env::args_os().nth(1) {
        Some(path) => PathBuf::from(path),
        None => std::env::current_dir().context(RunError::CurrentDirectory)?,
    };
    runtime::run(cwd)
}
