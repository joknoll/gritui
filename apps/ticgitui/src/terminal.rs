use std::io;

use crossterm::{
    cursor::Show,
    event::{DisableMouseCapture, EnableMouseCapture},
    execute,
    terminal::{
        EnterAlternateScreen, LeaveAlternateScreen, SetTitle, disable_raw_mode, enable_raw_mode,
    },
};
use ratatui::DefaultTerminal;
use rootcause::prelude::ResultExt;

use crate::runtime::{RunError, RunResult};

pub(crate) struct Tui {
    pub(crate) terminal: DefaultTerminal,
    mode: TerminalMode,
}

impl Tui {
    pub(crate) fn enter() -> RunResult<Self> {
        let previous_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = restore();
            previous_hook(info);
        }));
        let mut mode = TerminalMode { active: false };
        mode.enter()?;
        let terminal = DefaultTerminal::new(ratatui::backend::CrosstermBackend::new(io::stdout()))
            .context(RunError::Terminal("creating terminal backend"))?;
        Ok(Self { terminal, mode })
    }

    pub(crate) fn pause(&mut self) -> RunResult<()> {
        self.mode.pause()
    }

    pub(crate) fn resume(&mut self) -> RunResult<()> {
        self.mode.enter()?;
        self.terminal.clear().context(RunError::Terminal(
            "clearing terminal after external editor",
        ))
    }
}

struct TerminalMode {
    active: bool,
}

impl TerminalMode {
    fn enter(&mut self) -> RunResult<()> {
        self.active = true;
        enable_raw_mode().context(RunError::Terminal("enabling raw mode"))?;
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableMouseCapture,
            SetTitle("TicGit Board")
        )
        .context(RunError::Terminal("entering board screen"))
    }

    fn pause(&mut self) -> RunResult<()> {
        restore().context(RunError::Terminal("restoring terminal"))?;
        self.active = false;
        Ok(())
    }
}

impl Drop for TerminalMode {
    fn drop(&mut self) {
        if self.active {
            let _ = restore();
        }
    }
}

fn restore() -> io::Result<()> {
    let raw_mode = disable_raw_mode();
    let mut stdout = io::stdout();
    let mouse = execute!(stdout, DisableMouseCapture);
    let screen = execute!(stdout, LeaveAlternateScreen);
    let cursor = execute!(stdout, Show);
    raw_mode.and(mouse).and(screen).and(cursor)
}
