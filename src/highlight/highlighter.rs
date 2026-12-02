use rootcause::{Report, handlers, prelude::ResultExt};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StyledSpan {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) style: SyntaxStyle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Theme modifiers are independent flags that combine freely"
)]
pub(crate) struct SyntaxStyle {
    pub(crate) foreground: Option<(u8, u8, u8)>,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) underline: bool,
    pub(crate) crossed_out: bool,
    pub(crate) dim: bool,
}
use ropey::RopeSlice;
use std::{path::Path, time::Duration};
use tree_house::{
    Syntax,
    highlighter::{Highlight, HighlightEvent, Highlighter},
};

use super::{
    HighlightError, HighlightResult, helix_runtime::HelixRuntime, languages::Loader, theme::Theme,
};

/// Bounds parser time when a grammar is unusually slow on a file; the pane then stays plain.
const PARSE_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) struct SyntaxHighlighter {
    loader: Loader,
    theme: Theme,
}

impl SyntaxHighlighter {
    pub(crate) fn discover() -> HighlightResult<Self> {
        let runtime = HelixRuntime::new();
        if runtime.is_empty() {
            return Err(Report::new(HighlightError::NoRuntime));
        }
        Ok(Self {
            loader: Loader::discover(runtime)?,
            theme: Theme::embedded_dark_plus(),
        })
    }

    pub(crate) fn highlight_file(
        &self,
        path: &Path,
        source: &str,
    ) -> HighlightResult<Option<Vec<Vec<StyledSpan>>>> {
        let lang = self.loader.language_for_filename(path).or_else(|| {
            self.loader
                .language_for_shebang(source.lines().next().unwrap_or_default())
        });
        let Some(lang) = lang else { return Ok(None) };
        let rope = RopeSlice::from(source);
        let syntax = Syntax::new(rope, lang, PARSE_TIMEOUT, &self.loader)
            // tree-house's parse error implements only `Display`.
            .map_err(Report::<_>::new_custom::<handlers::Display>)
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
