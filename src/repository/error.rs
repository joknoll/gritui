use rootcause::Report;
use thiserror::Error;

/// The app shows every repository failure the same way, so the operation text is the
/// distinction; `CommitHook` carries the hook's own output as that text.
#[derive(Debug, Error)]
pub(crate) enum RepositoryError {
    #[error("{0}")]
    Operation(&'static str),
    #[error("commit hook output: {0}")]
    CommitHook(String),
}

pub(crate) type RepositoryResult<T> = Result<T, Report<RepositoryError>>;

pub(crate) const STATUS_SELECTION_CHANGED: &str =
    "status selection changed; refresh and select the file again";
pub(crate) const REVERT_ALLOWS_EXACT_EDITS: &str =
    "finish the revert first; only exact staging and unstaging are available";
pub(crate) const HISTORY_CURSOR_EXPIRED: &str = "history cursor expired";
pub(crate) const REWORD_PREVIEW_EXPIRED: &str = "reword preview expired; prepare it again";
pub(crate) const REWORD_TARGET_CHANGED: &str =
    "reword target changed since preview; prepare it again";

pub(crate) fn fail(operation: &'static str) -> Report<RepositoryError> {
    Report::new(RepositoryError::Operation(operation))
}

pub(crate) fn selection_changed() -> Report<RepositoryError> {
    fail(STATUS_SELECTION_CHANGED)
}
