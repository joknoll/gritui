use rootcause::Report;
use thiserror::Error;

pub(crate) type HighlightResult<T> = Result<T, Report<HighlightError>>;

#[derive(Debug, Error)]
pub(crate) enum HighlightError {
    #[error("no syntax runtime found; run `just runtime`")]
    NoRuntime,
    #[error("no Helix base languages.toml found beside an installed runtime")]
    NoRegistry,
    #[error("reading {0}")]
    ReadRegistry(std::path::PathBuf),
    #[error("{0}")]
    Registry(&'static str),
    #[error("no compiled grammar for '{0}'")]
    MissingGrammar(String),
    #[error("loading grammar '{0}'")]
    GrammarLoad(String),
    #[error("failed to parse source")]
    Parse,
}
