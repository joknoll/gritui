mod highlighter;
mod languages;
#[cfg(test)]
mod tests;
mod theme;

pub(crate) use highlighter::{StyledSpan, SyntaxHighlighter};
pub(crate) use theme::SyntaxStyle;
