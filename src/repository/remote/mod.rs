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

#[cfg(test)]
mod tests {
    use crossbeam_channel::{TryRecvError, bounded};

    use super::{Completion, report_progress};

    #[test]
    fn progress_does_not_replace_queued_output() {
        let (sender, receiver) = bounded(1);
        report_progress(&sender, "queued");
        report_progress(&sender, "dropped");
        assert!(matches!(
            receiver.try_recv(),
            Ok(Completion::OperationOutput(bytes)) if bytes == b"queued\n"
        ));
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
    }
}
