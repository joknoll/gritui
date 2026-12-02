mod error;
mod helix_runtime;
mod highlighter;
mod languages;
#[cfg(test)]
mod tests;
mod theme;

pub(crate) use error::{HighlightError, HighlightResult};
pub(crate) use highlighter::{StyledSpan, SyntaxHighlighter, SyntaxStyle};
