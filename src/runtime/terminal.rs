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
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
};
use std::{
    env, fs,
    io::{self, IsTerminal, Stdout, Write},
    path::Path,
    process::{Command, ExitStatus},
    time::{Duration, Instant},
};

use crate::{
    app::style::{ColorLevel, TerminalColors},
    highlight::Rgb,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub(crate) enum TerminalError {
    #[error("{0}")]
    Operation(&'static str),
    /// The terminal could not be put back after the editor; drawing cannot continue.
    #[error("restoring {0} after external editor")]
    Restore(&'static str),
    #[error("exited with {0}")]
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

/// How long a terminal may take to report its colours before they count as unknown.
const COLOR_PROBE_TIMEOUT: Duration = Duration::from_millis(250);
/// OSC 10 and 11 ask for the default foreground and background; the device-attributes
/// request after them is answered by every terminal, so its reply ends the wait early.
const COLOR_QUERY: &[u8] = b"\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b[c";

/// Asks the terminal for its default colours. Call it in raw mode before input polling starts,
/// so the replies are not read as keys. A terminal that does not answer leaves them unknown.
pub(crate) fn probe_colors() -> TerminalColors {
    let level = ColorLevel::detect(
        env::var("COLORTERM").ok().as_deref(),
        env::var("TERM").ok().as_deref(),
    );
    let reply = query_colors().unwrap_or_default();
    TerminalColors {
        foreground: osc_color(&reply, b"10"),
        background: osc_color(&reply, b"11"),
        level,
    }
}

fn query_colors() -> io::Result<Vec<u8>> {
    let stdin = io::stdin();
    if !stdin.is_terminal() || !io::stdout().is_terminal() {
        return Ok(Vec::new());
    }
    let mut stdout = io::stdout();
    stdout.write_all(COLOR_QUERY)?;
    stdout.flush()?;
    let deadline = Instant::now() + COLOR_PROBE_TIMEOUT;
    let mut reply = Vec::new();
    let mut buffer = [0; 256];
    while !answered_device_attributes(&reply) && reply.len() < 4096 {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let timeout = Timespec::try_from(left).map_err(io::Error::other)?;
        let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) => break,
            Ok(_) | Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
        match rustix::io::read(&stdin, &mut buffer) {
            Ok(0) => break,
            Ok(read) => reply.extend_from_slice(&buffer[..read]),
            Err(Errno::INTR | Errno::AGAIN) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(reply)
}

/// A primary device-attributes reply: `ESC [ ? … c`.
fn answered_device_attributes(reply: &[u8]) -> bool {
    reply.windows(3).enumerate().any(|(start, window)| {
        window == b"\x1b[?"
            && reply[start + 3..]
                .iter()
                .find(|byte| !(byte.is_ascii_digit() || **byte == b';'))
                == Some(&b'c')
    })
}

/// Parses `ESC ] <code> ; rgb:RRRR/GGGG/BBBB` from a reply, with one to four hex digits each.
pub(super) fn osc_color(reply: &[u8], code: &[u8]) -> Option<Rgb> {
    let prefix = [b"\x1b]".as_slice(), code, b";"].concat();
    let start = reply
        .windows(prefix.len())
        .position(|window| window == prefix)?
        + prefix.len();
    let body = &reply[start..];
    let end = body
        .iter()
        .position(|byte| *byte == 0x07 || *byte == 0x1b)
        .unwrap_or(body.len());
    let body = std::str::from_utf8(&body[..end]).ok()?;
    let channels = body
        .strip_prefix("rgb:")
        .or_else(|| body.strip_prefix("rgba:"))?;
    let mut parts = channels.split('/').map(|hex| {
        let digits = u32::try_from(hex.len())
            .ok()
            .filter(|len| (1..=4).contains(len))?;
        let value = u32::from_str_radix(hex, 16).ok()?;
        u8::try_from(value * 255 / (16u32.pow(digits) - 1)).ok()
    });
    Some((parts.next()??, parts.next()??, parts.next()??))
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
        .prefix("gritui-comment-")
        .suffix(".md")
        .tempfile()
        .context(TerminalError::Operation("creating comment editor file"))?;
    file.write_all(text.as_bytes())
        .context(TerminalError::Operation("writing comment editor file"))
        .attach_with(|| file.path().display().to_string())?;
    let path = file.into_temp_path();
    edit_file(command, &path)?;
    fs::read_to_string(&path)
        .context(TerminalError::Operation("reading comment editor file"))
        .attach_with(|| path.display().to_string())
}
