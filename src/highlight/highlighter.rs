#[derive(Clone)]
pub(crate) struct StyledSpan {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) style: SyntaxStyle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SyntaxStyle {
    pub(crate) foreground: Option<(u8, u8, u8)>,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) underline: bool,
    pub(crate) crossed_out: bool,
    pub(crate) dim: bool,
}
use std::path::Path;

use arborium::advanced::Span;
use rootcause::{Report, handlers, prelude::ResultExt};

use super::{
    HighlightError, HighlightResult,
    languages::{grammar_store, language_for, theme_scope},
    theme::Theme,
};

/// Tree-sitter highlighting with the grammars arborium compiles into the binary.
pub(crate) struct SyntaxHighlighter {
    highlighter: arborium::Highlighter,
    theme: Theme,
}

impl SyntaxHighlighter {
    pub(crate) fn new() -> Self {
        Self {
            highlighter: arborium::Highlighter::with_store(grammar_store()),
            theme: Theme::embedded_dark_plus(),
        }
    }

    /// Styled spans per line, or `None` for a file in no known language.
    pub(crate) fn highlight_file(
        &mut self,
        path: &Path,
        source: &str,
    ) -> HighlightResult<Option<Vec<Vec<StyledSpan>>>> {
        let Some(language) = language_for(path, source) else {
            return Ok(None);
        };
        let spans = match self.highlighter.highlight_spans(language, source) {
            Ok(spans) => spans,
            Err(arborium::Error::UnsupportedLanguage { .. }) => return Ok(None),
            Err(error) => {
                // arborium's error implements only `Display` for this report.
                return Err(Report::<_>::new_custom::<handlers::Display>(error))
                    .context(HighlightError::Parse)
                    .attach_with(|| path.display().to_string());
            }
        };
        Ok(Some(to_lines(source, self.flatten(source.len(), spans))))
    }

    /// Splits nested spans into ranges styled by every span that covers them, outermost
    /// first, so inner captures refine the style of the ones around them.
    fn flatten(&self, len: usize, mut spans: Vec<Span>) -> Vec<(usize, usize, SyntaxStyle)> {
        spans.retain(|span| span.start < span.end && span.end as usize <= len);
        // Outer spans first at the same start; later query patterns override earlier ones.
        spans.sort_by(|a, b| {
            a.start
                .cmp(&b.start)
                .then_with(|| b.end.cmp(&a.end))
                .then_with(|| a.pattern_index.cmp(&b.pattern_index))
        });
        let styles: Vec<SyntaxStyle> = spans
            .iter()
            .map(|span| self.theme.resolve(&theme_scope(&span.capture)))
            .collect();
        let mut events: Vec<(u32, bool, usize)> = Vec::with_capacity(spans.len() * 2);
        for (index, span) in spans.iter().enumerate() {
            events.push((span.start, true, index));
            events.push((span.end, false, index));
        }
        // Ends before starts at one position; starts keep their sorted order.
        events.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let mut ranges: Vec<(usize, usize, SyntaxStyle)> = Vec::new();
        let mut stack: Vec<usize> = Vec::new();
        let mut last = 0;
        for (position, start, index) in events {
            let position = position as usize;
            if position > last && !stack.is_empty() {
                let style = merge(stack.iter().map(|&index| styles[index]));
                if style != SyntaxStyle::default() {
                    match ranges.last_mut() {
                        Some(previous) if previous.1 == last && previous.2 == style => {
                            previous.1 = position;
                        }
                        _ => ranges.push((last, position, style)),
                    }
                }
            }
            last = last.max(position);
            if start {
                stack.push(index);
            } else if let Some(at) = stack.iter().rposition(|&open| open == index) {
                stack.remove(at);
            }
        }
        ranges
    }
}

fn merge(styles: impl Iterator<Item = SyntaxStyle>) -> SyntaxStyle {
    let mut out = SyntaxStyle::default();
    for style in styles {
        if style.foreground.is_some() {
            out.foreground = style.foreground;
        }
        out.bold |= style.bold;
        out.italic |= style.italic;
        out.underline |= style.underline;
        out.crossed_out |= style.crossed_out;
        out.dim |= style.dim;
    }
    out
}

pub(super) fn to_lines(
    source: &str,
    ranges: Vec<(usize, usize, SyntaxStyle)>,
) -> Vec<Vec<StyledSpan>> {
    let mut starts = vec![0];
    for (i, byte) in source.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(i + 1);
        }
    }
    let mut lines = vec![Vec::new(); starts.len()];
    for (start, end, style) in ranges {
        let mut at = start;
        while at < end {
            let line = starts.partition_point(|&s| s <= at).saturating_sub(1);
            let raw_end = source[at..end].find('\n').map_or(end, |n| at + n);
            let visible_end = raw_end.saturating_sub(usize::from(
                raw_end > starts[line] && source.as_bytes()[raw_end - 1] == b'\r',
            ));
            if at < visible_end {
                lines[line].push(StyledSpan {
                    start: at - starts[line],
                    end: visible_end - starts[line],
                    style,
                });
            }
            at = if raw_end < end { raw_end + 1 } else { end };
        }
    }
    lines
}
