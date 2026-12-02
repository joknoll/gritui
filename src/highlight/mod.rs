mod helix_runtime;
mod highlight_error;
mod highlighter;
mod languages;
#[cfg(test)]
mod tests;
mod theme;

pub(crate) use highlight_error::{HighlightError, HighlightResult};
pub(crate) use highlighter::{StyledSpan, SyntaxHighlighter, SyntaxStyle};
