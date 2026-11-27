use rootcause::{Report, handlers::Debug as DebugContext, prelude::ResultExt};
use thiserror::Error;

pub type Result<T> = std::result::Result<T, Report<HighlightError>>;

#[derive(Debug, Error)]
pub enum HighlightError {
    #[error("no Helix runtime found")]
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

#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
pub struct StyledSpan {
    pub start: usize,
    pub end: usize,
    pub style: SyntaxStyle,
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent modifiers are also the JSON protocol fields"
)]
pub struct SyntaxStyle {
    pub foreground: Option<(u8, u8, u8)>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub crossed_out: bool,
    pub dim: bool,
}
use ropey::RopeSlice;
use std::{path::Path, time::Duration};
use tree_house::{
    Syntax,
    highlighter::{Highlight, HighlightEvent, Highlighter},
};

mod languages;
mod runtime;
mod theme;

use languages::Loader;
use theme::Theme;

// TRADEOFF: Bound parser time even when a grammar is unusually slow on a file.
const PARSE_TIMEOUT: Duration = Duration::from_secs(15);

pub struct SyntaxHighlighter {
    loader: Loader,
    theme: Theme,
}

impl SyntaxHighlighter {
    pub fn discover() -> Result<Self> {
        let runtime = runtime::Runtime::new();
        if runtime.is_empty() {
            return Err(Report::new(HighlightError::NoRuntime));
        }
        Ok(Self {
            loader: Loader::discover(runtime)?,
            theme: Theme::embedded_dark_plus(),
        })
    }

    pub fn highlight_file(
        &self,
        path: &Path,
        source: &str,
    ) -> Result<Option<Vec<Vec<StyledSpan>>>> {
        let lang = self.loader.language_for_filename(path).or_else(|| {
            self.loader
                .language_for_shebang(source.lines().next().unwrap_or_default())
        });
        let Some(lang) = lang else { return Ok(None) };
        let rope = RopeSlice::from(source);
        let syntax = Syntax::new(rope, lang, PARSE_TIMEOUT, &self.loader)
            .map_err(Report::<_>::new_custom::<DebugContext>)
            .context(HighlightError::Parse)
            .attach_with(|| path.display().to_string())?;
        let mut highlighter = Highlighter::new(&syntax, rope, &self.loader, ..);
        let len = u32::try_from(source.len()).unwrap_or(u32::MAX);
        let mut stack: Vec<Highlight> = Vec::new();
        let mut ranges = Vec::new();
        let mut pos = 0;
        while pos < len {
            if pos == highlighter.next_event_offset() {
                let (event, new) = highlighter.advance();
                if event == HighlightEvent::Refresh {
                    stack.clear();
                }
                stack.extend(new);
            }
            let start = pos;
            let next = highlighter.next_event_offset();
            pos = if next == u32::MAX || next > len {
                len
            } else {
                next
            };
            if pos > start {
                ranges.push((start as usize, pos as usize, self.style_for(&stack)));
            }
        }
        Ok(Some(to_lines(source, ranges)))
    }

    fn style_for(&self, stack: &[Highlight]) -> SyntaxStyle {
        let mut out = SyntaxStyle::default();
        for &highlight in stack {
            let style = self.theme.resolve(&self.loader.scope_name(highlight));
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
}

fn to_lines(source: &str, ranges: Vec<(usize, usize, SyntaxStyle)>) -> Vec<Vec<StyledSpan>> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_byte_ranges_to_lines() {
        let style = SyntaxStyle {
            bold: true,
            ..SyntaxStyle::default()
        };
        for (source, range, expected) in [
            ("ab\ncd", (1, 4), vec![(0, 1, 2), (1, 0, 1)]),
            ("ab\r\ncd", (0, 6), vec![(0, 0, 2), (1, 0, 2)]),
            ("éx", (0, 3), vec![(0, 0, 3)]),
        ] {
            let lines = to_lines(source, vec![(range.0, range.1, style)]);
            let actual: Vec<_> = lines
                .iter()
                .enumerate()
                .flat_map(|(line, spans)| {
                    spans.iter().map(move |span| (line, span.start, span.end))
                })
                .collect();
            assert_eq!(actual, expected);
            assert!(lines.iter().flatten().all(|span| span.style.bold));
        }
    }
}
