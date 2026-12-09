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
        let owner = std::thread::current().id();
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // A worker can fail while the session keeps drawing (for example,
            // a watcher failure falls back to polling). Only the owner restores.
            if std::thread::current().id() == owner {
                restore();
            }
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

const PROBE_TIMEOUT: Duration = Duration::from_millis(250);
/// OSC 10/11 ask for colours, XTVERSION identifies the renderer, and the final device
/// attributes reply ends the wait. There is no separate wait for terminal identification.
const TERMINAL_QUERY: &[u8] = b"\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b[>0q\x1b[c";

pub(super) struct TerminalProbe {
    pub(super) colors: TerminalColors,
    pub(super) connected_graph: bool,
}

/// Probe before input polling starts, so terminal replies are not read as keys.
pub(super) fn probe() -> TerminalProbe {
    let level = ColorLevel::detect(
        env::var("COLORTERM").ok().as_deref(),
        env::var("TERM").ok().as_deref(),
    );
    let reply = query_terminal().unwrap_or_default();
    TerminalProbe {
        colors: TerminalColors {
            foreground: osc_color(&reply, b"10"),
            background: osc_color(&reply, b"11"),
            level,
        },
        connected_graph: connected_graph(&reply, env::var("GRITUI_GRAPH").ok().as_deref()),
    }
}

fn query_terminal() -> io::Result<Vec<u8>> {
    let stdin = io::stdin();
    if !stdin.is_terminal() || !io::stdout().is_terminal() {
        return Ok(Vec::new());
    }
    let mut stdout = io::stdout();
    stdout.write_all(TERMINAL_QUERY)?;
    stdout.flush()?;
    let started = Instant::now();
    let mut reply = Vec::new();
    let mut buffer = [0; 256];
    while !answered_device_attributes(&reply) && reply.len() < 4096 {
        let Some(left) = PROBE_TIMEOUT
            .checked_sub(started.elapsed())
            .filter(|time| !time.is_zero())
        else {
            break;
        };
        let timeout = Timespec::try_from(left).map_err(io::Error::other)?;
        let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) => break,
            Ok(_) => {}
            Err(Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
        }
        match rustix::io::read(&stdin, &mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                let bytes = buffer.get(..read).ok_or(io::ErrorKind::InvalidData)?;
                reply.extend_from_slice(bytes);
            }
            Err(Errno::INTR | Errno::AGAIN) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(reply)
}

fn reply_bodies<'a>(reply: &'a [u8], prefix: &'a [u8]) -> impl Iterator<Item = &'a [u8]> {
    reply
        .iter()
        .enumerate()
        .filter_map(move |(start, _)| reply.get(start..)?.strip_prefix(prefix))
}

/// A primary device-attributes reply: `ESC [ ? … c`.
fn answered_device_attributes(reply: &[u8]) -> bool {
    reply_bodies(reply, b"\x1b[?").any(|body| {
        body.iter()
            .find(|byte| !(byte.is_ascii_digit() || **byte == b';'))
            == Some(&b'c')
    })
}

fn connected_graph(reply: &[u8], override_style: Option<&str>) -> bool {
    match override_style {
        Some("connected") => return true,
        Some("classic") => return false,
        _ => {}
    }
    reply_bodies(reply, b"\x1bP>|").any(|body| {
        let Some(end) = body.iter().position(|&byte| byte == 0x1b) else {
            return false;
        };
        if !body
            .get(end..)
            .is_some_and(|tail| tail.starts_with(b"\x1b\\"))
        {
            return false;
        }
        let Some(version) = body
            .get(..end)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
        else {
            return false;
        };
        if let Some(version) = version
            .strip_prefix("kitty(")
            .and_then(|version| version.strip_suffix(')'))
        {
            return version_triplet(version).is_some_and(|version| version >= (0, 36, 2));
        }
        if let Some(version) = version.strip_prefix("ghostty ") {
            return version_triplet(version).is_some_and(|version| version >= (1, 0, 0));
        }
        if let Some(version) = version.strip_prefix("rex ") {
            return version_triplet(version).is_some_and(|version| version >= (1, 0, 2));
        }
        false
    })
}

fn version_triplet(version: &str) -> Option<(u32, u32, u32)> {
    let version = version.split(['-', '+']).next()?;
    let mut parts = version.split('.').map(str::parse::<u32>);
    Some((
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    ))
}

/// Parses `ESC ] <code> ; rgb:RRRR/GGGG/BBBB` from a reply, with one to four hex digits each.
fn osc_color(reply: &[u8], code: &[u8]) -> Option<Rgb> {
    let prefix = [b"\x1b]".as_slice(), code, b";"].concat();
    let body = reply_bodies(reply, &prefix).next()?;
    let body = body.split(|byte| matches!(byte, 0x07 | 0x1b)).next()?;
    let body = std::str::from_utf8(body).ok()?;
    let channels = body
        .strip_prefix("rgb:")
        .or_else(|| body.strip_prefix("rgba:"))?;
    let mut parts = channels.split('/').map(osc_channel);
    Some((parts.next()??, parts.next()??, parts.next()??))
}

fn osc_channel(hex: &str) -> Option<u8> {
    let max = match hex.len() {
        1 => 0xf,
        2 => 0xff,
        3 => 0xfff,
        4 => 0xffff,
        _ => return None,
    };
    let value = u32::from_str_radix(hex, 16).ok()?;
    u8::try_from(value.checked_mul(255)?.checked_div(max)?).ok()
}

/// Best-effort even during panic. Attempt both steps regardless of either failure.
fn restore() {
    drop(disable_raw_mode());
    drop(execute!(
        io::stdout(),
        DisableBracketedPaste,
        PopKeyboardEnhancementFlags,
        LeaveAlternateScreen,
        Show
    ));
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

#[cfg(test)]
mod tests {
    use super::{answered_device_attributes, connected_graph, osc_color};

    #[test]
    fn connected_graph_requires_a_complete_supported_version_reply_or_an_override() {
        for (reply, supported) in [
            (b"\x1bP>|kitty(0.36.2)\x1b\\\x1b[?62;c".as_slice(), true),
            (b"\x1bP>|kitty(0.36.1)\x1b\\", false),
            (b"\x1bP>|ghostty 1.0.0-dev+abcd\x1b\\", true),
            (b"\x1bP>|rex 1.0.2-snapshot.2949\x1b\\\x1b[?62;22c", true),
            (b"\x1bP>|rex 1.0.1\x1b\\", false),
            (b"\x1bP>|tmux 3.5\x1b\\", false),
            (b"\x1bP>|kitty(0.40.2)", false),
            (b"\x1bP>|kitty(0.40.2)\x1b[?62;c", false),
            (b"\x1bP>|kitty(0.40.2x)\x1b\\", false),
            (b"\x1b[?62;c", false),
        ] {
            assert_eq!(connected_graph(reply, None), supported, "{reply:?}");
            assert!(connected_graph(reply, Some("connected")));
            assert!(!connected_graph(reply, Some("classic")));
        }
    }

    #[test]
    fn device_attributes_can_follow_a_malformed_reply() {
        assert!(!answered_device_attributes(b"\x1b[?62;"));
        assert!(!answered_device_attributes(b"\x1b[?62;p c"));
        assert!(answered_device_attributes(b"\x1b[?62;p\x1b[?62;22c"));
    }

    /// Terminals answer OSC 10/11 with one to four hex digits per channel, ended by BEL or ST.
    #[test]
    fn colour_replies_parse() {
        let reply = b"\x1b]10;rgb:d4d4/d4d4/d4d4\x07\x1b]11;rgb:1e/1e/1e\x1b\\\x1b[?62;22c";
        assert_eq!(osc_color(reply, b"10"), Some((212, 212, 212)));
        assert_eq!(osc_color(reply, b"11"), Some((30, 30, 30)));
        assert_eq!(
            osc_color(b"\x1b]10;rgb:f/80/abc\x07", b"10"),
            Some((255, 128, 171))
        );
        assert_eq!(
            osc_color(b"\x1b]11;rgba:ffff/0000/8888/ffff\x1b\\", b"11"),
            Some((255, 0, 136))
        );
        for malformed in [
            b"\x1b[?1;2c".as_slice(),
            b"\x1b]10;rgb:zz/00/00\x07",
            b"\x1b]10;rgb:fffff/00/00\x07",
            b"\x1b]10;rgb:/00/00\x07",
            b"\x1b]10;rgb:\xff/00/00\x07",
            b"\x1b]10;rgb:ff/00\x07",
        ] {
            assert_eq!(osc_color(malformed, b"10"), None);
        }
    }
}
