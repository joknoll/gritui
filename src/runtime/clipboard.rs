use crossbeam_channel::{Receiver, Sender, TrySendError, bounded, unbounded};
use rootcause::{Report, prelude::ResultExt};
use std::{
    io::Write,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use thiserror::Error;

use super::event_loop::{RuntimeError, RuntimeResult};
use crate::app::{Draft, ExternalError, ExternalReply};

#[derive(Debug, Error)]
pub(super) enum ClipboardError {
    #[error("{0}")]
    Operation(&'static str),
    #[error("clipboard command exited with {0}")]
    Exit(std::process::ExitStatus),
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
    let mut stdin = child
        .stdin
        .take()
        .expect("child stdin was configured as piped");
    // A command that never reads would block this write once the pipe fills.
    let text = text.to_owned();
    let (finished, written) = bounded(1);
    thread::spawn(move || finished.send(stdin.write_all(text.as_bytes())));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(COPY_POLL),
            Ok(None) => {
                // Killing the command closes the pipe, which ends the write.
                let _ = child.kill();
                let _ = child.wait();
                return Err(Report::new(ClipboardError::TimedOut(timeout)))
                    .attach_with(|| command.to_owned());
            }
            Err(error) => {
                return Err(error)
                    .context(ClipboardError::Operation("waiting for clipboard command"));
            }
        }
    };
    // A background process the command started can hold the pipe without reading it.
    // The writer then stays blocked, detached, and the copy is reported as timed out.
    let Ok(written) = written.recv_deadline(deadline) else {
        return Err(Report::new(ClipboardError::TimedOut(timeout)))
            .attach_with(|| command.to_owned());
    };
    written.context(ClipboardError::Operation(
        "writing review to clipboard command",
    ))?;
    if !status.success() {
        return Err(Report::new(ClipboardError::Exit(status)));
    }
    Ok(())
}
