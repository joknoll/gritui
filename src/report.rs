use rootcause::{Report, report_attachments::ReportAttachments};
use std::fmt::{Display, Write};

/// One UI line: each context down first chain of causes, with its text attachments
/// (command, path, ref, or reason) in parentheses.
///
/// `Display` prints whole tree with source locations, which belongs in fatal report.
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
    // Only failing context formatter can fail this; keep its partial text and go on.
    write!(summary, "{context}").ok();
    // Source locations and other typed attachments belong in fatal report only.
    for attachment in attachments {
        let text = attachment
            .downcast_inner::<String>()
            .map(String::as_str)
            .or_else(|| attachment.downcast_inner::<&str>().copied());
        if let Some(text) = text {
            summary.push_str(" (");
            summary.push_str(&text.split_whitespace().collect::<Vec<_>>().join(" "));
            summary.push(')');
        }
    }
}

#[cfg(test)]
mod tests;
