use super::state::NoteEditor;
use crate::app::{Side, Target, chrome};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub(super) fn note_scope(target: &Target) -> String {
    match target {
        Target::File { .. } | Target::Source { range: None, .. } => "File".into(),
        Target::Hunk { .. } => "Whole hunk".into(),
        Target::Lines {
            start, end, side, ..
        } => {
            let side = if *side == Side::Old { "old" } else { "new" };
            if start == end {
                format!("Line {start} · {side}")
            } else {
                format!("Lines {start}–{end} · {side}")
            }
        }
        Target::Source {
            range: Some((start, end)),
            ..
        } => {
            if start == end {
                format!("Line {start}")
            } else {
                format!("Lines {start}–{end}")
            }
        }
    }
}

const COMMENT_CARD_MAX_WIDTH: usize = 96;
const COMMENT_EDITOR_BG: Color = Color::Reset;
const COMMENT_SAVED_BG: Color = Color::Reset;
const COMMENT_TEXT: Color = Color::Rgb(225, 232, 240);
const COMMENT_MUTED: Color = Color::Rgb(151, 169, 189);
const COMMENT_SAVED_BORDER: Color = Color::Rgb(74, 90, 108);

fn comment_heading(target: &Target) -> String {
    match target {
        Target::File { .. } | Target::Source { range: None, .. } => "Comment on this file".into(),
        Target::Hunk { .. } => "Comment on this hunk".into(),
        Target::Lines {
            start, end, side, ..
        } => {
            let old = if *side == Side::Old { "old " } else { "" };
            if start == end {
                format!("Comment on {old}line {start}")
            } else {
                format!("Comment on {old}lines {start}–{end}")
            }
        }
        Target::Source {
            range: Some((start, end)),
            ..
        } => {
            if start == end {
                format!("Comment on line {start}")
            } else {
                format!("Comment on lines {start}–{end}")
            }
        }
    }
}

fn comment_card_dimensions(width: usize) -> (usize, usize, usize) {
    let indent = if width >= 20 { 2 } else { 0 };
    let card = width.saturating_sub(indent).min(COMMENT_CARD_MAX_WIDTH);
    let content = match card {
        0..=2 => card,
        3..=5 => card - 2,
        _ => card - 4,
    };
    (indent, card, content)
}

/// Wrap a bounded portion of a comment. These are content rows; the card owns
/// borders and padding so every edge remains aligned at narrow terminal widths.
fn comment_lines(text: &str, width: usize, max_rows: usize) -> (Vec<Line<'static>>, bool) {
    if max_rows == 0 || width == 0 {
        return (Vec::new(), !text.is_empty());
    }
    let mut rows = Vec::new();
    let mut row = String::new();
    let mut used = 0;
    let character_budget = width.saturating_mul(max_rows).saturating_mul(4).max(1);
    for (index, ch) in text.chars().enumerate() {
        if index >= character_budget {
            if rows.len() < max_rows {
                rows.push(Line::raw(row));
            }
            return (rows, true);
        }
        let mut ch = if ch == '\n' || !ch.is_control() {
            ch
        } else {
            ' '
        };
        let mut columns = ch.width().unwrap_or(0);
        if columns > width {
            ch = '�';
            columns = 1;
        }
        if ch == '\n' || used + columns > width {
            rows.push(Line::raw(row));
            if rows.len() >= max_rows {
                return (rows, true);
            }
            row = String::new();
            used = 0;
            if ch == '\n' {
                continue;
            }
        }
        row.push(ch);
        used += columns;
    }
    if rows.len() < max_rows {
        rows.push(Line::raw(row));
    }
    (rows, false)
}

fn comment_card_edge(
    label: &str,
    indent: usize,
    width: usize,
    top: bool,
    border: Color,
    background: Color,
    label_color: Color,
) -> Line<'static> {
    let frame = Style::default().fg(border).bg(background);
    let mut spans = vec![Span::raw(" ".repeat(indent))];
    if width < 2 {
        spans.push(Span::styled("─".repeat(width), frame));
        return Line::from(spans);
    }
    let inside = width - 2;
    let label = if label.is_empty() || inside < 4 {
        String::new()
    } else {
        format!(" {} ", chrome::fit(label, inside - 2))
    };
    let fill = inside.saturating_sub(UnicodeWidthStr::width(label.as_str()));
    spans.push(Span::styled(if top { "╭" } else { "╰" }, frame));
    if !label.is_empty() {
        spans.push(Span::styled(
            label,
            Style::default().fg(label_color).bg(background),
        ));
    }
    spans.push(Span::styled("─".repeat(fill), frame));
    spans.push(Span::styled(if top { "╮" } else { "╯" }, frame));
    Line::from(spans)
}

fn comment_card_row(
    body: Line<'static>,
    indent: usize,
    width: usize,
    border: Color,
    background: Color,
) -> Line<'static> {
    let frame = Style::default().fg(border).bg(background);
    let text_style = Style::default()
        .fg(COMMENT_TEXT)
        .bg(background)
        .patch(body.style);
    let padding = usize::from(width >= 6);
    let content_width = match width {
        0..=2 => width,
        _ => width - 2 - padding * 2,
    };
    let mut spans = vec![Span::raw(" ".repeat(indent))];
    if width >= 3 {
        spans.push(Span::styled("│", frame));
    }
    if padding > 0 {
        spans.push(Span::styled(" ", text_style));
    }
    let used = body.width().min(content_width);
    for span in body.spans {
        spans.push(Span::styled(span.content, text_style.patch(span.style)));
    }
    spans.push(Span::styled(
        " ".repeat(content_width.saturating_sub(used) + padding),
        text_style,
    ));
    if width >= 3 {
        spans.push(Span::styled("│", frame));
    }
    Line::from(spans)
}

fn comment_actions(content_width: usize) -> &'static str {
    if content_width >= 45 {
        "Enter save · Shift-Enter newline · Esc cancel"
    } else if content_width >= 23 {
        "Enter save · Esc cancel"
    } else if content_width >= 10 {
        "Enter save"
    } else {
        ""
    }
}

pub(super) fn note_editor_projection(
    editor: &NoteEditor,
    width: usize,
    height: usize,
) -> (Vec<Line<'static>>, usize) {
    if width == 0 || height == 0 {
        return (Vec::new(), 0);
    }
    let (indent, card_width, content_width) = comment_card_dimensions(width);
    let card_height = (height.saturating_sub(height / 2) + 1)
        .clamp(3, 12)
        .min(height);
    let framed = card_width >= 3 && card_height >= 3;
    let error_height = usize::from(editor.error.is_some() && card_height >= 4);
    let max_body = card_height
        .saturating_sub(if framed { 2 } else { 0 })
        .saturating_sub(error_height)
        .max(1);
    let min_body = max_body.min(3);
    let cursor = editor.cursor.min(editor.text.len());
    let budget = content_width.saturating_mul(max_body + 1).max(1);
    let mut start = cursor;
    let mut line_breaks = 0;
    for (index, ch) in editor.text[..cursor].char_indices().rev().take(budget) {
        if ch == '\n' {
            line_breaks += 1;
        }
        if line_breaks >= max_body {
            break;
        }
        start = index;
    }
    let mut end = cursor;
    line_breaks = 0;
    for (index, ch) in editor.text[cursor..].char_indices().take(budget) {
        if ch == '\n' {
            line_breaks += 1;
        }
        if line_breaks >= max_body {
            break;
        }
        end = cursor + index + ch.len_utf8();
    }
    let prefix = format!("{}▏", &editor.text[start..cursor]);
    let text = format!("{prefix}{}", &editor.text[cursor..end]);
    let prefix_rows = comment_lines(&prefix, content_width, budget + 1).0;
    let cursor_row = prefix_rows.len().saturating_sub(1);
    let cursor_byte = prefix_rows
        .last()
        .and_then(|line| line.spans.first())
        .map_or(0, |span| span.content.len().saturating_sub('▏'.len_utf8()));
    let mut body = comment_lines(&text, content_width, budget.saturating_mul(2) + 1).0;
    if let Some(row) = body.get_mut(cursor_row) {
        let text = row
            .spans
            .first()
            .map(|span| span.content.to_string())
            .unwrap_or_default();
        if text
            .get(cursor_byte..)
            .is_some_and(|text| text.starts_with('▏'))
        {
            *row = Line::from(vec![
                Span::raw(text[..cursor_byte].to_owned()),
                Span::styled(
                    "▏",
                    Style::default()
                        .fg(Color::Rgb(10, 24, 34))
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(text[cursor_byte + '▏'.len_utf8()..].to_owned()),
            ]);
        }
    }
    if editor.text.is_empty() {
        let placeholder = chrome::fit("Write a comment…", content_width.saturating_sub(1));
        if let Some(row) = body.first_mut() {
            row.spans.push(Span::styled(
                placeholder,
                Style::default()
                    .fg(COMMENT_MUTED)
                    .add_modifier(Modifier::ITALIC),
            ));
        }
    }
    let offset = cursor_row.saturating_sub(max_body / 2);
    let visible_cursor = cursor_row.saturating_sub(offset);
    let mut visible = body
        .into_iter()
        .skip(offset)
        .take(max_body)
        .collect::<Vec<_>>();
    let body_height = visible.len().max(min_body);
    while visible.len() < body_height {
        visible.push(Line::raw(""));
    }
    let mut rows = Vec::new();
    if framed {
        let heading = format!(
            "{}{}",
            comment_heading(&editor.target),
            if start > 0 || offset > 0 { " ↑" } else { "" }
        );
        rows.push(comment_card_edge(
            &heading,
            indent,
            card_width,
            true,
            Color::Cyan,
            COMMENT_EDITOR_BG,
            COMMENT_TEXT,
        ));
    }
    let cursor_row = rows.len() + visible_cursor;
    for row in visible {
        rows.push(comment_card_row(
            row,
            indent,
            card_width,
            Color::Cyan,
            COMMENT_EDITOR_BG,
        ));
    }
    if error_height > 0
        && let Some(error) = &editor.error
    {
        let error = chrome::fit(
            &error
                .chars()
                .take(content_width.saturating_mul(2))
                .collect::<String>(),
            content_width,
        );
        rows.push(comment_card_row(
            Line::styled(error, Style::default().fg(Color::LightRed)),
            indent,
            card_width,
            Color::Cyan,
            COMMENT_EDITOR_BG,
        ));
    }
    if framed {
        let footer = if error_height == 0 {
            editor
                .error
                .as_deref()
                .unwrap_or_else(|| comment_actions(content_width))
        } else {
            comment_actions(content_width)
        };
        rows.push(comment_card_edge(
            footer,
            indent,
            card_width,
            false,
            Color::Cyan,
            COMMENT_EDITOR_BG,
            if editor.error.is_some() && error_height == 0 {
                Color::LightRed
            } else {
                COMMENT_MUTED
            },
        ));
    }
    (rows, cursor_row)
}

pub(in crate::app) fn note_editor_lines(
    editor: &NoteEditor,
    width: usize,
    height: usize,
) -> Vec<Line<'static>> {
    note_editor_projection(editor, width, height).0
}

pub(in crate::app) fn note_editor_cursor_row(
    editor: &NoteEditor,
    width: usize,
    height: usize,
) -> usize {
    note_editor_projection(editor, width, height).1
}

pub(in crate::app) fn note_lines(
    note: &crate::app::review::Note,
    width: usize,
    height: usize,
) -> Vec<Line<'static>> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let (indent, card_width, content_width) = comment_card_dimensions(width);
    let card_height = (height / 2 + 1).clamp(3, 10).min(height);
    let framed = card_width >= 3 && card_height >= 3;
    let (body, clipped) = comment_lines(
        &note.text,
        content_width,
        card_height
            .saturating_sub(if framed { 2 } else { 0 })
            .max(1),
    );
    let stale = note.stale || note.anchor.as_ref().is_some_and(|anchor| anchor.stale);
    let mut rows = Vec::new();
    if framed {
        let heading = if stale {
            format!("Stale · {}", comment_heading(&note.target))
        } else {
            comment_heading(&note.target)
        };
        rows.push(comment_card_edge(
            &heading,
            indent,
            card_width,
            true,
            COMMENT_SAVED_BORDER,
            COMMENT_SAVED_BG,
            if stale { Color::Yellow } else { COMMENT_MUTED },
        ));
    }
    for row in body {
        rows.push(comment_card_row(
            row,
            indent,
            card_width,
            COMMENT_SAVED_BORDER,
            COMMENT_SAVED_BG,
        ));
    }
    if framed {
        rows.push(comment_card_edge(
            if clipped { "… e to read more" } else { "" },
            indent,
            card_width,
            false,
            COMMENT_SAVED_BORDER,
            COMMENT_SAVED_BG,
            COMMENT_MUTED,
        ));
    }
    rows
}

#[cfg(test)]
#[path = "comment_render_tests.rs"]
mod comment_render_tests;
