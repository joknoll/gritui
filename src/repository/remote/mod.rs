pub(super) mod fetch;
mod http;
pub(super) mod push;

use std::fmt::Display;

use crossbeam_channel::Sender;

use super::Completion;

/// Streamed progress may be dropped under backpressure. The worker sends the
/// returned operation result separately as a final completion.
fn report_progress(completions: &Sender<Completion>, line: impl Display) {
    drop(completions.try_send(Completion::OperationOutput(
        format!("{line}\n").into_bytes(),
    )));
}
