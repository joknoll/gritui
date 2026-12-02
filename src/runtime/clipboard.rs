use crossbeam_channel::{Receiver, Sender, TrySendError, bounded, unbounded};
use rootcause::{Report, prelude::ResultExt};
use std::{
    io::Write,
    process::{Command, Stdio},
    thread,
};

use thiserror::Error;

use crate::app::{Draft, ExternalError, ExternalReply};

#[derive(Debug, Error)]
enum ClipboardError {
    #[error("{0}")]
    Operation(&'static str),
    #[error("clipboard command exited with {0}")]
    Exit(std::process::ExitStatus),
    #[error("clipboard is busy with another export")]
    Busy,
}

/// Copies a review through the configured clipboard command on its own thread. One
/// copy runs at a time; the event loop holds input until its reply arrives.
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
                let result = copy_review(&job.command, &job.text).context(ExternalError::Clipboard);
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

    /// Returns the reply to deliver now when the copy cannot be queued.
    pub(super) fn copy(
        &self,
        command: String,
        text: String,
        draft: Draft,
    ) -> Option<ExternalReply> {
        let job = ClipboardJob {
            command,
            text,
            draft,
        };
        match self.jobs.try_send(job) {
            Ok(()) => None,
            Err(TrySendError::Full(job) | TrySendError::Disconnected(job)) => {
                Some(ExternalReply::ReviewCopied {
                    draft: job.draft,
                    result: Err(Report::new(ClipboardError::Busy))
                        .context(ExternalError::Clipboard),
                })
            }
        }
    }
}

fn copy_review(command: &str, text: &str) -> Result<(), Report<ClipboardError>> {
    let mut child = Command::new(command)
        .args(["--type", "text/markdown"])
        .stdin(Stdio::piped())
        .spawn()
        .context(ClipboardError::Operation("starting clipboard command"))
        .attach_with(|| command.to_owned())?;
    let written = child
        .stdin
        .take()
        .expect("child stdin was configured as piped")
        .write_all(text.as_bytes());
    let status = child.wait();
    written.context(ClipboardError::Operation(
        "writing review to clipboard command",
    ))?;
    let status = status.context(ClipboardError::Operation("waiting for clipboard command"))?;
    if !status.success() {
        return Err(Report::new(ClipboardError::Exit(status)));
    }
    Ok(())
}
