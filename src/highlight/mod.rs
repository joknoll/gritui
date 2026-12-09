mod highlighter;
mod languages;
#[cfg(test)]
mod tests;
mod theme;

pub(crate) use highlighter::{StyledSpan, SyntaxHighlighter};
pub(crate) use theme::{Rgb, SyntaxStyle, ThemeColors};

/// Interface colours from the syntax theme, so the UI matches the code it shows.
pub(crate) fn theme_colors() -> ThemeColors {
    theme::Theme::embedded_dark_plus().interface_colors()
}
