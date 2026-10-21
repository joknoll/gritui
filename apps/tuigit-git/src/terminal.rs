use anyhow::{Context, Result};
use crossterm::{
    event::{
        DisableBracketedPaste, EnableBracketedPaste, KeyboardEnhancementFlags,
        PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    fs,
    fs::OpenOptions,
    io::{self, Stdout, Write},
    path::Path,
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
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
    pub fn enter() -> Result<Self> {
        enable_raw_mode().context("enabling terminal raw mode")?;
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
            return Err(error).context("entering alternate screen");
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
                Err(error).context("creating terminal backend")
            }
        }
    }
}

pub fn edit_file(command: &str, path: &Path) -> Result<()> {
    EXTERNAL_EDITOR_ACTIVE.store(true, Ordering::Release);
    let _active = ExternalEditorInput;
    let _input = TERMINAL_INPUT
        .lock()
        .map_err(|_| anyhow::anyhow!("terminal input lock is poisoned"))?;
    disable_raw_mode().context("suspending terminal raw mode")?;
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
        return Err(error).context("suspending terminal screen");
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
    raw_mode.context("restoring terminal raw mode after editor")?;
    screen.context("restoring terminal screen after editor")?;
    let status = status.context("starting external editor")?;
    if !status.success() {
        anyhow::bail!("external editor exited with {status}");
    }
    Ok(())
}

pub fn edit_text(command: &str, text: &str) -> Result<String> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let path =
        std::env::temp_dir().join(format!("tuigit-git-note-{}-{nonce}.md", std::process::id()));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .with_context(|| format!("writing {}", path.display()))?;
    let result = edit_file(command, &path).and_then(|()| {
        fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))
    });
    let _ = fs::remove_file(path);
    result
}

impl Drop for Tui {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            self.terminal.backend_mut(),
            DisableBracketedPaste,
            PopKeyboardEnhancementFlags,
            LeaveAlternateScreen,
        );
        let _ = self.terminal.show_cursor();
    }
}
