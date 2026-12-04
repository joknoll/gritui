use rootcause::Report;
use thiserror::Error;

pub(crate) type HighlightResult<T> = Result<T, Report<HighlightError>>;

#[derive(Debug, Error)]
pub(crate) enum HighlightError {
    #[error("failed to parse source")]
    Parse,
}
