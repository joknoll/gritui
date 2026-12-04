use crate::app::widgets;
use crate::highlight::{StyledSpan, SyntaxStyle};
use crate::repository::{DiffLine, DiffLineType, FileDiff};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use similar::{ChangeTag, TextDiff};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const DIFF_ADD_BG: Color = Color::Rgb(35, 50, 40);
const DIFF_ADD_GUTTER_BG: Color = Color::Rgb(40, 80, 50);
const DIFF_ADD_WORD_BG: Color = Color::Rgb(40, 85, 55);
const DIFF_DELETE_BG: Color = Color::Rgb(50, 35, 35);
const DIFF_DELETE_GUTTER_BG: Color = Color::Rgb(80, 40, 40);
const DIFF_DELETE_WORD_BG: Color = Color::Rgb(100, 50, 50);
const DIFF_HUNK_BG: Color = Color::Rgb(35, 35, 55);

pub(in crate::app) fn prepare_emphasis(diff: &FileDiff) -> Vec<Vec<(usize, usize)>> {
    let mut result = Vec::new();
    for hunk in &diff.hunks {
        let offset = result.len();
        result.resize(offset + hunk.lines.len(), Vec::new());
        let mut index = 0;
        while index < hunk.lines.len() {
            if hunk.lines[index].line_type != DiffLineType::Delete {
                index += 1;
                continue;
            }
            let delete_start = index;
            while index < hunk.lines.len() && hunk.lines[index].line_type == DiffLineType::Delete {
                index += 1;
            }
            let delete_end = index;
            let add_start = index;
            while index < hunk.lines.len() && hunk.lines[index].line_type == DiffLineType::Add {
                index += 1;
            }
            for pair in 0..(delete_end - delete_start).min(index - add_start) {
                let delete = delete_start + pair;
                let add = add_start + pair;
                let (deleted, added) =
                    changed_word_ranges(&hunk.lines[delete].content, &hunk.lines[add].content);
                result[offset + delete] = deleted;
                result[offset + add] = added;
            }
        }
    }
    result
}

type WordRanges = Vec<(usize, usize)>;

fn changed_word_ranges(old: &str, new: &str) -> (WordRanges, WordRanges) {
    const SIMILARITY_DENOMINATOR: usize = 5;
    let diff = TextDiff::configure().diff_words(old, new);
    let (mut deleted, mut added, mut old_at, mut new_at, mut unchanged) =
        (Vec::new(), Vec::new(), 0, 0, 0);
    for change in diff.iter_all_changes() {
        let len = change.value().len();
        match change.tag() {
            ChangeTag::Equal => {
                if change
                    .value()
                    .chars()
                    .any(|character| !character.is_whitespace())
                {
                    unchanged += change.value().trim().len();
                }
                old_at += len;
                new_at += len;
            }
            ChangeTag::Delete => {
                deleted.push((old_at, old_at + len));
                old_at += len;
            }
            ChangeTag::Insert => {
                added.push((new_at, new_at + len));
                new_at += len;
            }
        }
    }
    let total = old.trim().len().max(new.trim().len());
    if total == 0 || unchanged < total.div_ceil(SIMILARITY_DENOMINATOR) {
        (Vec::new(), Vec::new())
    } else {
        (deleted, added)
    }
}

fn hunk_header_line(content: &str, width: usize, selected: bool) -> Line<'_> {
    let base = Style::default().bg(if selected {
        widgets::selection_style(true).bg.unwrap_or(DIFF_HUNK_BG)
    } else {
        DIFF_HUNK_BG
    });
    let mut spans = vec![Span::styled("           ", base)];
    for token in content.split_inclusive(' ') {
        let style = if token.starts_with('-') {
            base.fg(Color::Rgb(220, 130, 130))
        } else if token.starts_with('+') {
            base.fg(Color::Rgb(140, 210, 160))
        } else if token.starts_with("@@") {
            base.fg(if selected {
                Color::Yellow
            } else {
                Color::Rgb(100, 170, 230)
            })
            .add_modifier(Modifier::BOLD)
        } else {
            base.fg(Color::Gray)
        };
        spans.push(Span::styled(token, style));
    }
    let used = 11 + content.trim_end_matches(['\r', '\n']).chars().count();
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), base));
    }
    Line::from(spans)
}

pub(in crate::app) fn diff_line<'a>(
    line: &'a DiffLine,
    syntax: &'a [StyledSpan],
    emphasis: &[(usize, usize)],
    width: usize,
    horizontal: usize,
    selected: bool,
) -> Line<'a> {
    if line.line_type == DiffLineType::Header {
        return hunk_header_line(&line.content, width, selected);
    }
    let old = line
        .position
        .old_lineno
        .map_or(String::new(), |number| number.to_string());
    let new = line
        .position
        .new_lineno
        .map_or(String::new(), |number| number.to_string());
    let background = if selected {
        widgets::selection_style(true).bg.unwrap_or(Color::DarkGray)
    } else {
        match line.line_type {
            DiffLineType::Add => DIFF_ADD_BG,
            DiffLineType::Delete => DIFF_DELETE_BG,
            DiffLineType::Header => DIFF_HUNK_BG,
            DiffLineType::None => Color::Reset,
        }
    };
    let mut gutter_style = Style::default()
        .fg(match line.line_type {
            DiffLineType::Add => Color::Rgb(140, 200, 160),
            DiffLineType::Delete => Color::Rgb(200, 140, 140),
            DiffLineType::Header => Color::Rgb(86, 156, 214),
            DiffLineType::None if selected => Color::Yellow,
            DiffLineType::None => Color::DarkGray,
        })
        .bg(match line.line_type {
            DiffLineType::Add => DIFF_ADD_GUTTER_BG,
            DiffLineType::Delete => DIFF_DELETE_GUTTER_BG,
            _ => background,
        });
    if selected {
        gutter_style = gutter_style
            .bg(background)
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
    }
    let gutter = format!("{old:>4} {new:>4}  ");
    let content = line.content.as_ref();
    let mut content_spans = Vec::new();
    let mut cuts = vec![0, content.len()];
    cuts.extend(syntax.iter().flat_map(|span| [span.start, span.end]));
    cuts.extend(emphasis.iter().flat_map(|&(start, end)| [start, end]));
    cuts.retain(|offset| *offset <= content.len() && content.is_char_boundary(*offset));
    cuts.sort_unstable();
    cuts.dedup();
    for range in cuts.windows(2) {
        let (start, end) = (range[0], range[1]);
        if start == end {
            continue;
        }
        let mut style = syntax
            .iter()
            .find(|span| span.start <= start && end <= span.end)
            .map_or_else(
                || Style::default().bg(background),
                |span| syntax_style(span.style, background),
            );
        if emphasis
            .iter()
            .any(|&(from, to)| from <= start && end <= to)
        {
            style = style
                .bg(match line.line_type {
                    DiffLineType::Add => DIFF_ADD_WORD_BG,
                    DiffLineType::Delete => DIFF_DELETE_WORD_BG,
                    _ => background,
                })
                .add_modifier(Modifier::BOLD);
        }
        content_spans.push(Span::styled(&content[start..end], style));
    }
    let code_width = width.saturating_sub(UnicodeWidthStr::width(gutter.as_str()));
    let mut spans = vec![Span::styled(gutter, gutter_style)];
    let mut visible = clip_spans(content_spans, horizontal, code_width);
    let used = visible
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum::<usize>();
    spans.append(&mut visible);
    if used < code_width {
        spans.push(Span::styled(
            " ".repeat(code_width - used),
            Style::default().bg(background),
        ));
    }
    Line::from(spans)
}

fn clip_spans(spans: Vec<Span<'_>>, mut skip: usize, width: usize) -> Vec<Span<'_>> {
    let mut remaining = width;
    let mut result = Vec::new();
    for span in spans {
        if remaining == 0 {
            break;
        }
        let mut text = String::new();
        for character in span.content.chars() {
            let columns = UnicodeWidthChar::width(character).unwrap_or(0);
            if skip >= columns {
                skip -= columns;
                continue;
            }
            if skip > 0 {
                skip = 0;
                if remaining > 0 {
                    text.push(' ');
                    remaining -= 1;
                }
                continue;
            }
            if columns > remaining {
                break;
            }
            text.push(character);
            remaining -= columns;
        }
        if !text.is_empty() {
            result.push(Span::styled(text, span.style));
        }
    }
    result
}

pub(in crate::app) fn syntax_style(style: SyntaxStyle, background: Color) -> Style {
    let mut out = Style::default().bg(background);
    if let Some((r, g, b)) = style.foreground {
        out = out.fg(Color::Rgb(r, g, b));
    }
    if style.bold {
        out = out.add_modifier(Modifier::BOLD);
    }
    if style.italic {
        out = out.add_modifier(Modifier::ITALIC);
    }
    if style.underline {
        out = out.add_modifier(Modifier::UNDERLINED);
    }
    if style.crossed_out {
        out = out.add_modifier(Modifier::CROSSED_OUT);
    }
    if style.dim {
        out = out.add_modifier(Modifier::DIM);
    }
    out
}
