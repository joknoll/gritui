use std::path::Path;

use arborium::advanced::Span;

use super::{
    languages::{grammar_store, language_for, theme_scope},
    theme::{SyntaxStyle, Theme},
};

#[derive(Clone)]
pub(crate) struct StyledSpan {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) style: SyntaxStyle,
}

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

    /// Styled spans per line, or `None` when no compiled-in grammar reads the file. A file
    /// that fails to highlight shows as plain text, so the failure is not reported.
    pub(crate) fn highlight_file(
        &mut self,
        path: &Path,
        source: &str,
    ) -> Option<Vec<Vec<StyledSpan>>> {
        let language = language_for(path, source)?;
        let spans = self.highlighter.highlight_spans(language, source).ok()?;
        Some(to_lines(source, flatten(source, &spans, &self.theme)))
    }
}

type StyledRange = (usize, usize, SyntaxStyle);

struct Capture {
    start: usize,
    end: usize,
    pattern_index: u32,
    style: SyntaxStyle,
}

impl Capture {
    fn from_span(source: &str, span: &Span, theme: &Theme) -> Option<Self> {
        let start = usize::try_from(span.start).ok()?;
        let end = usize::try_from(span.end).ok()?;
        if start >= end || source.get(start..end).is_none() {
            return None;
        }
        Some(Self {
            start,
            end,
            pattern_index: span.pattern_index,
            style: theme.resolve(&theme_scope(&span.capture)),
        })
    }
}

enum Event {
    Start(SyntaxStyle),
    End,
}

/// Splits overlapping captures into ranges styled by every capture that covers them.
pub(super) fn flatten(source: &str, spans: &[Span], theme: &Theme) -> Vec<StyledRange> {
    let mut captures: Vec<_> = spans
        .iter()
        .filter_map(|span| Capture::from_span(source, span, theme))
        .collect();
    // Outer spans first at the same start; later query patterns override earlier ones.
    captures.sort_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then_with(|| b.end.cmp(&a.end))
            .then_with(|| a.pattern_index.cmp(&b.pattern_index))
    });
    let mut events: Vec<_> = captures
        .into_iter()
        .enumerate()
        .flat_map(|(index, capture)| {
            [
                (capture.start, Event::Start(capture.style), index),
                (capture.end, Event::End, index),
            ]
        })
        .collect();
    // Ends before starts at one position; starts keep their sorted order.
    events.sort_by_key(|(position, event, _)| (*position, matches!(event, Event::Start(_))));
    let mut ranges: Vec<StyledRange> = Vec::new();
    let mut active = Vec::new();
    let mut last = 0;
    for (position, event, index) in events {
        if position > last && !active.is_empty() {
            let style = merge(active.iter().map(|&(_, style)| style));
            if style != SyntaxStyle::default() {
                if let Some((_, end, previous)) = ranges.last_mut()
                    && *end == last
                    && *previous == style
                {
                    *end = position;
                } else {
                    ranges.push((last, position, style));
                }
            }
        }
        last = position;
        match event {
            Event::Start(style) => active.push((index, style)),
            Event::End => {
                if let Some(at) = active.iter().rposition(|&(open, _)| open == index) {
                    active.remove(at);
                }
            }
        }
    }
    ranges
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

pub(super) fn to_lines(source: &str, ranges: Vec<StyledRange>) -> Vec<Vec<StyledSpan>> {
    let mut starts = vec![0];
    starts.extend(
        source
            .match_indices('\n')
            .filter_map(|(offset, newline)| offset.checked_add(newline.len())),
    );
    let mut lines = vec![Vec::new(); starts.len()];
    for (start, end, style) in ranges {
        let Some(text) = source.get(start..end) else {
            continue;
        };
        // The first fragment starts at its byte column; subsequent ones start at zero.
        let Some(line) = starts
            .partition_point(|&offset| offset <= start)
            .checked_sub(1)
        else {
            continue;
        };
        let Some(mut column) = starts
            .get(line)
            .and_then(|&offset| start.checked_sub(offset))
        else {
            continue;
        };
        for (spans, fragment) in lines.iter_mut().skip(line).zip(text.split('\n')) {
            // Preserve the existing trimming at the end of each styled fragment, even
            // when the capture ends at a carriage return that isn't part of CRLF.
            let visible = fragment.strip_suffix('\r').unwrap_or(fragment);
            if !visible.is_empty()
                && let Some(end) = column.checked_add(visible.len())
            {
                spans.push(StyledSpan {
                    start: column,
                    end,
                    style,
                });
            }
            column = 0;
        }
    }
    lines
}
