use crossbeam_channel::{Receiver, Sender, TrySendError, bounded, unbounded};
use rootcause::{Report, prelude::ResultExt};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::{Errno, ioctl_fionbio},
};
use std::{
    io::{self, ErrorKind, Write},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use thiserror::Error;

use super::error::{RuntimeError, RuntimeResult};
use crate::app::{Draft, ExternalError, ExternalReply};

#[derive(Debug, Error)]
pub(super) enum ClipboardError {
    #[error("{0}")]
    Operation(&'static str),
    #[error("clipboard command exited with {0}")]
    Exit(ExitStatus),
    #[error("clipboard is busy with another export")]
    Busy,
    #[error("clipboard command did not finish within {} seconds", .0.as_secs())]
    TimedOut(Duration),
}

/// Input waits for the copy, so a clipboard command that hangs must not hold it for long.
const COPY_TIMEOUT: Duration = Duration::from_secs(5);
const COPY_POLL: Duration = Duration::from_millis(10);

/// Copies a review through the configured clipboard command on its own thread. One
/// copy runs at a time; the event loop holds input until its reply arrives, which
/// is at most `COPY_TIMEOUT` later.
pub(super) struct ClipboardWorker {
    jobs: Sender<ClipboardJob>,
    pub(super) replies: Receiver<ExternalReply>,
}

struct ClipboardJob {
    command: String,
    text: String,
    draft: Draft,
}

impl ClipboardWorker {
    pub(super) fn start() -> Self {
        let (jobs, queued) = bounded::<ClipboardJob>(1);
        let (sender, replies) = unbounded();
        thread::spawn(move || {
            while let Ok(job) = queued.recv() {
                let result = copy_review(&job.command, &job.text, COPY_TIMEOUT)
                    .context(ExternalError::Clipboard);
                let reply = ExternalReply::ReviewCopied {
                    draft: job.draft,
                    result,
                };
                if sender.send(reply).is_err() {
                    break;
                }
            }
        });
        Self { jobs, replies }
    }

    /// Returns the reply to deliver now when another copy is still running. A worker
    /// that hung up panicked, which ends the session like any other worker's.
    pub(super) fn copy(
        &self,
        command: String,
        text: String,
        draft: Draft,
    ) -> RuntimeResult<Option<ExternalReply>> {
        let job = ClipboardJob {
            command,
            text,
            draft,
        };
        match self.jobs.try_send(job) {
            Ok(()) => Ok(None),
            Err(TrySendError::Full(job)) => Ok(Some(ExternalReply::ReviewCopied {
                draft: job.draft,
                result: Err(Report::new(ClipboardError::Busy)).context(ExternalError::Clipboard),
            })),
            Err(TrySendError::Disconnected(_)) => {
                Err(Report::new(RuntimeError::WorkerStopped("clipboard")))
            }
        }
    }
}

/// Pipes `text` to the clipboard command and waits for it to exit, both within
/// `timeout`. Close the pipe before waiting for the command and try to kill and
/// reap it on failures that leave it running. A clipboard command may legitimately
/// leave helpers behind to serve the selection, so those are not killed.
pub(super) fn copy_review(
    command: &str,
    text: &str,
    timeout: Duration,
) -> Result<(), Report<ClipboardError>> {
    let mut child = Command::new(command)
        .args(["--type", "text/markdown"])
        .stdin(Stdio::piped())
        .spawn()
        .context(ClipboardError::Operation("starting clipboard command"))
        .attach_with(|| command.to_owned())?;
    let Some(input) = child.stdin.take() else {
        stop(&mut child);
        return Err(Report::new(ClipboardError::Operation(
            "opening input to clipboard command",
        )))
        .attach_with(|| command.to_owned());
    };
    let started = Instant::now();
    let written = write_input(&input, text.as_bytes(), started, timeout);
    // Closing the pipe ends the command's input whether the write finished, failed,
    // or ran out of time; a helper that inherited it sees end of input too.
    drop(input);
    let Some(written) = written else {
        stop(&mut child);
        return Err(Report::new(ClipboardError::TimedOut(timeout)))
            .attach_with(|| command.to_owned());
    };
    let status = match wait_until(&mut child, started, timeout) {
        Ok(Some(status)) => status,
        Ok(None) => {
            stop(&mut child);
            return Err(Report::new(ClipboardError::TimedOut(timeout)))
                .attach_with(|| command.to_owned());
        }
        Err(error) => {
            stop(&mut child);
            return Err(error).context(ClipboardError::Operation("waiting for clipboard command"));
        }
    };
    written.context(ClipboardError::Operation(
        "writing comments to clipboard command",
    ))?;
    if !status.success() {
        return Err(Report::new(ClipboardError::Exit(status)));
    }
    Ok(())
}

fn time_remaining(started: Instant, timeout: Duration) -> Option<Duration> {
    timeout
        .checked_sub(started.elapsed())
        .filter(|time| !time.is_zero())
}

/// Returns `None` if the time budget runs out before the write finishes.
fn write_input(
    mut input: &ChildStdin,
    mut text: &[u8],
    started: Instant,
    timeout: Duration,
) -> Option<io::Result<()>> {
    // Only this process holds the write end, so the command's input stays blocking.
    if let Err(error) = ioctl_fionbio(input, true) {
        return Some(Err(error.into()));
    }
    while !text.is_empty() {
        let remaining = time_remaining(started, timeout)?;
        match input.write(text) {
            Ok(0) => return Some(Err(ErrorKind::WriteZero.into())),
            Ok(written) => {
                let Some(rest) = text.get(written..) else {
                    return Some(Err(io::Error::other(
                        "clipboard write exceeded input length",
                    )));
                };
                text = rest;
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                if let Err(error) = wait_writable(input, remaining) {
                    return Some(Err(error));
                }
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Some(Err(error)),
        }
    }
    Some(Ok(()))
}

/// Returns once the pipe has room, its reader is gone, or `timeout` passes; the next
/// write tells which.
fn wait_writable(input: &ChildStdin, timeout: Duration) -> io::Result<()> {
    let timeout = Timespec::try_from(timeout).map_err(io::Error::other)?;
    let mut fds = [PollFd::new(input, PollFlags::OUT)];
    match poll(&mut fds, Some(&timeout)) {
        Ok(_) | Err(Errno::INTR) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Returns `None` when the command is still running after the time budget runs out.
fn wait_until(
    child: &mut Child,
    started: Instant,
    timeout: Duration,
) -> io::Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let Some(remaining) = time_remaining(started, timeout) else {
            return Ok(None);
        };
        thread::sleep(remaining.min(COPY_POLL));
    }
}

/// Best-effort cleanup: reap even if killing fails, and leave the process group
/// alone so helpers survive. Neither failure replaces the original copy error.
fn stop(child: &mut Child) {
    drop(child.kill());
    drop(child.wait());
}
