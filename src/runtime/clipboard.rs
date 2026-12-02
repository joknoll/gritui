use crossbeam_channel::{Receiver, Sender, TrySendError, bounded, unbounded};
use rootcause::{Report, prelude::ResultExt};
use std::{
    io::Write,
    process::{Command, Stdio},
    thread,
};

use super::event_loop::{RuntimeError, RuntimeResult};
use crate::app::{Draft, ExternalReply};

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
                let result = copy_review(&job.command, &job.text);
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
                    result: Err(Report::new(RuntimeError::ClipboardUnavailable)),
                })
            }
        }
    }
}

fn copy_review(command: &str, text: &str) -> RuntimeResult<()> {
    let mut child = Command::new(command)
        .args(["--type", "text/markdown"])
        .stdin(Stdio::piped())
        .spawn()
        .context(RuntimeError::ClipboardFailed)
        .attach_with(|| format!("starting {command}"))?;
    let written = child
        .stdin
        .take()
        .expect("child stdin was configured as piped")
        .write_all(text.as_bytes());
    let status = child.wait();
    written
        .context(RuntimeError::ClipboardFailed)
        .attach("writing markdown")?;
    let status = status
        .context(RuntimeError::ClipboardFailed)
        .attach("waiting for clipboard command")?;
    if !status.success() {
        return Err(Report::new(RuntimeError::ClipboardExit(status)));
    }
    Ok(())
}
