use rootcause::Report;

pub(crate) fn error_message<C: ?Sized>(error: &Report<C>) -> String {
    let context = error.format_current_context();
    match error.children().iter().next() {
        Some(cause) => format!("{context}: {}", cause.format_current_context()),
        None => context.to_string(),
    }
}
