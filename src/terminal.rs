//! Raw mode and the alternate screen, and handing the terminal to an external editor.
use crossterm::{
    cursor::Show,
    event::{
        DisableBracketedPaste, EnableBracketedPaste, KeyboardEnhancementFlags,
        PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use rootcause::{Report, prelude::ResultExt};
use std::{
    fs,
    io::{self, Stdout, Write},
    path::Path,
    process::{Command, ExitStatus},
};
use thiserror::Error;

#[derive(Debug, Error)]
pub(crate) enum TerminalError {
    #[error("{0}")]
    Operation(&'static str),
    /// The terminal could not be put back after the editor; drawing cannot continue.
    #[error("restoring {0} after external editor")]
    Restore(&'static str),
    #[error("external editor exited with {0}")]
    EditorExit(ExitStatus),
}

pub(crate) type TerminalResult<T> = Result<T, Report<TerminalError>>;

/// Raw mode plus the alternate screen; dropping it restores the terminal the user had.
pub(crate) struct AlternateScreen {
    pub(crate) terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl AlternateScreen {
    pub(crate) fn enter() -> TerminalResult<Self> {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            previous(info);
        }));
        enable_raw_mode().context(TerminalError::Operation("enabling terminal raw mode"))?;
        let mut stdout = io::stdout();
        if let Err(error) = execute!(
            stdout,
            EnterAlternateScreen,
            EnableBracketedPaste,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES),
        ) {
            restore();
            return Err(error).context(TerminalError::Operation("entering alternate screen"));
        }
        match Terminal::new(CrosstermBackend::new(stdout)) {
            Ok(terminal) => Ok(Self { terminal }),
            Err(error) => {
                restore();
                Err(error).context(TerminalError::Operation("creating terminal backend"))
            }
        }
    }
}

impl Drop for AlternateScreen {
    fn drop(&mut self) {
        restore();
    }
}

/// Leaves the alternate screen; also runs from the panic hook, so it ignores failures.
fn restore() {
    let _ = disable_raw_mode();
    let _ = execute!(
        io::stdout(),
        DisableBracketedPaste,
        PopKeyboardEnhancementFlags,
        LeaveAlternateScreen,
        Show
    );
}

/// Runs `command path` with the normal screen, then takes the terminal back.
pub(crate) fn edit_file(command: &str, path: &Path) -> TerminalResult<()> {
    disable_raw_mode().context(TerminalError::Operation("suspending terminal raw mode"))?;
    if let Err(error) = execute!(
        io::stdout(),
        DisableBracketedPaste,
        PopKeyboardEnhancementFlags,
        LeaveAlternateScreen
    ) {
        resume_after_editor()?;
        return Err(error).context(TerminalError::Operation("suspending terminal screen"));
    }
    let status = Command::new("sh")
        .arg("-c")
        .arg(format!("exec {command} \"$1\""))
        .arg("gritui-editor")
        .arg(path)
        .status();
    resume_after_editor()?;
    let status = status
        .context(TerminalError::Operation("starting external editor"))
        .attach_with(|| path.display().to_string())?;
    if !status.success() {
        return Err(Report::new(TerminalError::EditorExit(status)))
            .attach_with(|| path.display().to_string());
    }
    Ok(())
}

fn resume_after_editor() -> TerminalResult<()> {
    let raw = enable_raw_mode();
    let screen = execute!(
        io::stdout(),
        EnterAlternateScreen,
        EnableBracketedPaste,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    );
    raw.context(TerminalError::Restore("raw mode"))?;
    screen.context(TerminalError::Restore("alternate screen"))
}

/// Edits `text` in a temporary Markdown file and returns what the editor saved.
pub(crate) fn edit_text(command: &str, text: &str) -> TerminalResult<String> {
    let mut file = tempfile::Builder::new()
        .prefix("gritui-note-")
        .suffix(".md")
        .tempfile()
        .context(TerminalError::Operation("creating note editor file"))?;
    file.write_all(text.as_bytes())
        .context(TerminalError::Operation("writing note editor file"))
        .attach_with(|| file.path().display().to_string())?;
    let path = file.into_temp_path();
    edit_file(command, &path)?;
    fs::read_to_string(&path)
        .context(TerminalError::Operation("reading note editor file"))
        .attach_with(|| path.display().to_string())
}
