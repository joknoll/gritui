use rootcause::{Report, report_attachments::ReportAttachments};
use std::fmt::{Display, Write};

/// One UI line: each context down the first chain of causes, with its text attachments
/// (a command, path, ref, or reason) in parentheses.
///
/// `Display` prints the whole tree with source locations, which belongs in the fatal report.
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
    // Only a failing context formatter can fail this; keep its partial text and go on.
    match write!(summary, "{context}") {
        Ok(()) | Err(std::fmt::Error) => {}
    }
    // Source locations and other typed attachments belong in the fatal report only.
    for attachment in attachments {
        let text = attachment
            .downcast_inner::<String>()
            .map(String::as_str)
            .or_else(|| attachment.downcast_inner::<&str>().copied());
        if let Some(text) = text {
            summary.push_str(" (");
            let mut words = text.split_whitespace();
            if let Some(first) = words.next() {
                summary.push_str(first);
                for word in words {
                    summary.push(' ');
                    summary.push_str(word);
                }
            }
            summary.push(')');
        }
    }
}

#[cfg(test)]
mod tests;
