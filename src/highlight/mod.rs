mod error;
mod highlighter;
mod languages;
#[cfg(test)]
mod tests;
mod theme;

pub(crate) use error::{HighlightError, HighlightResult};
pub(crate) use highlighter::{StyledSpan, SyntaxHighlighter};
pub(crate) use theme::SyntaxStyle;
