use rootcause::{Report, report_attachments::ReportAttachments};
use std::fmt::{Display, Write};

/// One line for the UI: each context down the first chain of causes, with the text
/// attached to it (a command, path, ref, or reason) in parentheses on one line.
///
/// A report's `Display` prints the whole tree with source locations; that belongs in the fatal
/// report after the terminal is restored, not in a status line or pane.
pub(crate) fn error_summary<C: ?Sized>(error: &Report<C>) -> String {
    let mut summary = String::new();
    push_step(
        &mut summary,
        error.format_current_context(),
        error.attachments(),
    );
    let mut cause = error.children().iter().next();
    while let Some(report) = cause {
        summary.push_str(": ");
        push_step(
            &mut summary,
            report.format_current_context(),
            report.attachments(),
        );
        cause = report.children().iter().next();
    }
    summary
}

fn push_step(summary: &mut String, context: impl Display, attachments: &ReportAttachments) {
    let _ = write!(summary, "{context}");
    // Source locations and other typed attachments belong in the fatal report only.
    for attachment in attachments {
        let text = attachment
            .downcast_inner::<String>()
            .map(String::as_str)
            .or_else(|| attachment.downcast_inner::<&str>().copied());
        if let Some(text) = text {
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let _ = write!(summary, " ({text})");
        }
    }
}

#[cfg(test)]
mod tests;
