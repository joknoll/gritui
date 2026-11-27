use crate::runtime::{RuntimeError, RuntimeResult};
use crossterm::{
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
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) static EXTERNAL_EDITOR_ACTIVE: AtomicBool = AtomicBool::new(false);
pub(crate) static EXTERNAL_EDITOR_RETURNED: AtomicBool = AtomicBool::new(false);
pub(crate) static TERMINAL_INPUT: Mutex<()> = Mutex::new(());

struct ExternalEditorInput;

impl Drop for ExternalEditorInput {
    fn drop(&mut self) {
        EXTERNAL_EDITOR_RETURNED.store(true, Ordering::Release);
    }
}

pub type TuiTerminal = Terminal<CrosstermBackend<Stdout>>;

pub struct Tui {
    pub terminal: TuiTerminal,
}

impl Tui {
    pub fn enter() -> RuntimeResult<Self> {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            previous(info);
        }));
        enable_raw_mode().context(RuntimeError::Terminal("enabling terminal raw mode"))?;
        let mut stdout = io::stdout();
        if let Err(error) = execute!(
            stdout,
            EnterAlternateScreen,
            EnableBracketedPaste,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES),
        ) {
            let _ = disable_raw_mode();
            let _ = execute!(
                io::stdout(),
                DisableBracketedPaste,
                PopKeyboardEnhancementFlags,
                LeaveAlternateScreen
            );
            return Err(error).context(RuntimeError::Terminal("entering alternate screen"));
        }
        match Terminal::new(CrosstermBackend::new(stdout)) {
            Ok(terminal) => Ok(Self { terminal }),
            Err(error) => {
                let _ = disable_raw_mode();
                let _ = execute!(
                    io::stdout(),
                    DisableBracketedPaste,
                    PopKeyboardEnhancementFlags,
                    LeaveAlternateScreen
                );
                Err(error).context(RuntimeError::Terminal("creating terminal backend"))
            }
        }
    }
}

pub fn edit_file(command: &str, path: &Path) -> RuntimeResult<()> {
    EXTERNAL_EDITOR_ACTIVE.store(true, Ordering::Release);
    let _active = ExternalEditorInput;
    let _input = TERMINAL_INPUT
        .lock()
        .map_err(|_| Report::new(RuntimeError::InputLock))?;
    disable_raw_mode().context(RuntimeError::Terminal("suspending terminal raw mode"))?;
    if let Err(error) = execute!(
        io::stdout(),
        DisableBracketedPaste,
        PopKeyboardEnhancementFlags,
        LeaveAlternateScreen
    ) {
        let _ = enable_raw_mode();
        let _ = execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableBracketedPaste,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );
        return Err(error).context(RuntimeError::Terminal("suspending terminal screen"));
    }
    let status = Command::new("sh")
        .arg("-c")
        .arg(format!("exec {command} \"$1\""))
        .arg("tuigit-git-editor")
        .arg(path)
        .status();
    let raw_mode = enable_raw_mode();
    let screen = execute!(
        io::stdout(),
        EnterAlternateScreen,
        EnableBracketedPaste,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    );
    raw_mode.context(RuntimeError::Terminal(
        "restoring terminal raw mode after editor",
    ))?;
    screen.context(RuntimeError::Terminal(
        "restoring terminal screen after editor",
    ))?;
    let status = status.context(RuntimeError::Terminal("starting external editor"))?;
    if !status.success() {
        return Err(
            Report::<RuntimeError>::new(RuntimeError::EditorExit(status))
                .attach(path.display().to_string()),
        );
    }
    Ok(())
}

pub fn edit_text(command: &str, text: &str) -> RuntimeResult<String> {
    let mut file = tempfile::Builder::new()
        .prefix("tuigit-git-note-")
        .suffix(".md")
        .tempfile()
        .context(RuntimeError::Terminal("creating note editor file"))?;
    file.write_all(text.as_bytes())
        .context(RuntimeError::Terminal("writing note editor file"))
        .attach_with(|| file.path().display().to_string())?;
    let path = file.into_temp_path();
    edit_file(command, &path)?;
    fs::read_to_string(&path)
        .context(RuntimeError::Terminal("reading note editor file"))
        .attach_with(|| path.display().to_string())
}

impl Drop for Tui {
    fn drop(&mut self) {
        restore();
    }
}

fn restore() {
    let _ = disable_raw_mode();
    let _ = execute!(
        io::stdout(),
        DisableBracketedPaste,
        PopKeyboardEnhancementFlags,
        LeaveAlternateScreen,
        crossterm::cursor::Show
    );
}
