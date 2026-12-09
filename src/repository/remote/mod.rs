pub(super) mod fetch;
mod http;
pub(super) mod push;

use std::fmt::Display;

use crossbeam_channel::Sender;

use super::Completion;

/// Drops progress under backpressure; worker sends operation's result as its own final completion.
pub(super) fn report_progress(completions: &Sender<Completion>, line: impl Display) {
    drop(completions.try_send(Completion::OperationOutput(
        format!("{line}\n").into_bytes(),
    )));
}
