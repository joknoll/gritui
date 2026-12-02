use rootcause::Report;

/// One line for the UI: the report's own context and its first cause.
///
/// A report's `Display` prints the whole tree with source locations; that belongs in the fatal
/// report after the terminal is restored, not in a status line or pane.
pub(crate) fn error_summary<C: ?Sized>(error: &Report<C>) -> String {
    let context = error.format_current_context();
    match error.children().iter().next() {
        Some(cause) => format!("{context}: {}", cause.format_current_context()),
        None => context.to_string(),
    }
}
