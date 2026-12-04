use super::state::NoteEditor;
use crate::app::review::{Side, Target};
use crate::app::{style, widgets};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub(super) fn note_scope(target: &Target) -> String {
    match target {
        Target::File { .. } | Target::Source { range: None, .. } => "File".into(),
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

pub(super) const COMMENT_CARD_MAX_WIDTH: usize = 96;

/// The bar down a comment's left edge, in the colour reserved for comments.
const BAR: &str = "▌";

fn comment_heading(target: &Target) -> String {
    match target {
        Target::File { .. } | Target::Source { range: None, .. } => "Comment on this file".into(),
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

/// The indent before a comment block, its width, and the width left for text after the bar.
fn comment_card_dimensions(width: usize) -> (usize, usize, usize) {
    let indent = if width >= 20 { 2 } else { 0 };
    let card = width.saturating_sub(indent).min(COMMENT_CARD_MAX_WIDTH);
    let content = if card < 4 { card } else { card - 3 };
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

/// One row of a comment block: the bar, then `body` on the tinted background to `width`.
fn comment_card_row(body: Line<'static>, indent: usize, width: usize) -> Line<'static> {
    let tint = style::surface();
    let text_style = tint.patch(body.style);
    let mut spans = vec![Span::raw(" ".repeat(indent))];
    let content_width = if width < 4 {
        width
    } else {
        spans.push(Span::styled(BAR, tint.fg(style::palette().comment)));
        spans.push(Span::styled(" ", tint));
        width - 3
    };
    let mut used = 0;
    for span in body.spans {
        let room = content_width - used;
        if room == 0 {
            break;
        }
        let content = if span.width() > room {
            widgets::fit(&span.content, room)
        } else {
            span.content.into_owned()
        };
        used += UnicodeWidthStr::width(content.as_str());
        spans.push(Span::styled(content, text_style.patch(span.style)));
    }
    spans.push(Span::styled(
        " ".repeat(content_width.saturating_sub(used) + usize::from(width >= 4)),
        tint,
    ));
    Line::from(spans)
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
    // One heading row and the body; the cursor row stays near the middle of short panes, so
    // the heading stays in view.
    let card_height = height.saturating_sub(height / 2).clamp(2, 11).min(height);
    let framed = card_width >= 4 && card_height >= 2;
    let error_height = usize::from(editor.error.is_some() && card_height >= 3);
    let max_body = card_height
        .saturating_sub(usize::from(framed))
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
            .map_or_default(|span| span.content.to_string());
        if text
            .get(cursor_byte..)
            .is_some_and(|text| text.starts_with('▏'))
        {
            *row = Line::from(vec![
                Span::raw(text[..cursor_byte].to_owned()),
                Span::styled(
                    "▏",
                    Style::default()
                        .fg(style::palette().on_accent())
                        .bg(style::palette().accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(text[cursor_byte + '▏'.len_utf8()..].to_owned()),
            ]);
        }
    }
    if editor.text.is_empty() {
        let placeholder = widgets::fit("Write a comment…", content_width.saturating_sub(1));
        if let Some(row) = body.first_mut() {
            row.spans.push(Span::styled(
                placeholder,
                Style::default()
                    .fg(style::palette().muted)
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
        // Without room for its own row, an error replaces the heading.
        let heading = match &editor.error {
            Some(error) if error_height == 0 => {
                Line::styled(error.clone(), Style::default().fg(style::palette().deleted))
            }
            _ => Line::styled(
                heading,
                Style::default()
                    .fg(style::palette().comment)
                    .add_modifier(Modifier::BOLD),
            ),
        };
        rows.push(comment_card_row(heading, indent, card_width));
    }
    let cursor_row = rows.len() + visible_cursor;
    for row in visible {
        rows.push(comment_card_row(row, indent, card_width));
    }
    if error_height > 0
        && let Some(error) = &editor.error
    {
        let error = widgets::fit(
            &error
                .chars()
                .take(content_width.saturating_mul(2))
                .collect::<String>(),
            content_width,
        );
        rows.push(comment_card_row(
            Line::styled(error, Style::default().fg(style::palette().deleted)),
            indent,
            card_width,
        ));
    }
    (rows, cursor_row)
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
    let framed = card_width >= 4 && card_height >= 3;
    // The heading and a possible "read more" row take two rows of a framed block.
    let (body, clipped) = comment_lines(
        &note.text,
        content_width,
        card_height
            .saturating_sub(if framed { 2 } else { 0 })
            .max(1),
    );
    let stale = note.stale || note.anchor.as_ref().is_some_and(|anchor| anchor.stale);
    let muted = style::muted();
    let mut rows = Vec::new();
    if framed {
        let heading = if stale {
            Line::from(vec![
                Span::styled("stale · ", Style::default().fg(style::palette().attention)),
                Span::styled(comment_heading(&note.target), muted),
            ])
        } else {
            Line::styled(comment_heading(&note.target), muted)
        };
        rows.push(comment_card_row(heading, indent, card_width));
    }
    for row in body {
        rows.push(comment_card_row(row, indent, card_width));
    }
    if framed && clipped {
        rows.push(comment_card_row(
            Line::styled("… e to read more", muted),
            indent,
            card_width,
        ));
    }
    rows
}
