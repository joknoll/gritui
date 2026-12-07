use crate::app::notes::NoteEditor;
use crate::app::review::{Side, Target};
use crate::app::ui::{style::Palette, widgets};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

fn line_scope(target: &Target) -> Option<((u32, u32), Option<Side>)> {
    if let Target::Lines { lines, .. } = target {
        let (side, range) = lines.location();
        return Some((range.bounds(), Some(side)));
    }
    let (_, range) = target.source_location()?;
    Some((range?.bounds(), None))
}

pub(super) fn note_scope(target: &Target) -> String {
    let Some(((start, end), side)) = line_scope(target) else {
        return "File".into();
    };
    let side = match side {
        Some(Side::Old) => " · old",
        Some(Side::New) => " · new",
        None => "",
    };
    if start == end {
        return format!("Line {start}{side}");
    }
    format!("Lines {start}–{end}{side}")
}

pub(in crate::app) const COMMENT_CARD_MAX_WIDTH: usize = 96;

/// The bar down a comment's left edge, in the colour reserved for comments.
const BAR: &str = "▌";
const CURSOR: char = '▏';

fn comment_heading(target: &Target) -> String {
    let Some(((start, end), side)) = line_scope(target) else {
        return "Comment on this file".into();
    };
    let old = if side == Some(Side::Old) { "old " } else { "" };
    if start == end {
        return format!("Comment on {old}line {start}");
    }
    format!("Comment on {old}lines {start}–{end}")
}

fn framed_width(width: usize) -> Option<usize> {
    width.checked_sub(3).filter(|&content| content > 0)
}

/// The indent before a comment block, its width, and the width left for text after the bar.
fn comment_card_dimensions(width: usize) -> (usize, usize, usize) {
    let indent = if width >= 20 { 2 } else { 0 };
    let card = width.saturating_sub(indent).min(COMMENT_CARD_MAX_WIDTH);
    (indent, card, framed_width(card).unwrap_or(card))
}

/// Wrap a bounded portion of a comment. These are content rows; the card owns
/// borders and padding so every edge remains aligned at narrow terminal widths.
fn comment_lines(text: &str, width: usize, max_rows: usize) -> (Vec<Line<'static>>, bool) {
    if max_rows == 0 || width == 0 {
        return (Vec::new(), !text.is_empty());
    }
    let mut rows = Vec::new();
    let mut row = String::new();
    let mut room = width;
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
        if ch == '\n' || columns > room {
            rows.push(Line::raw(row));
            if rows.len() >= max_rows {
                return (rows, true);
            }
            row = String::new();
            room = width;
            if ch == '\n' {
                continue;
            }
        }
        let Some(remaining) = room.checked_sub(columns) else {
            break;
        };
        row.push(ch);
        room = remaining;
    }
    if rows.len() < max_rows {
        rows.push(Line::raw(row));
    }
    (rows, false)
}

/// One row of a comment block: the bar, then `body` on the tinted background to `width`.
fn comment_card_row(
    body: Line<'static>,
    indent: usize,
    width: usize,
    palette: &Palette,
) -> Line<'static> {
    let tint = palette.surface();
    let text_style = tint.patch(body.style);
    let mut spans = vec![Span::raw(" ".repeat(indent))];
    let mut room = width;
    let framed = framed_width(width);
    if let Some(content) = framed {
        spans.push(Span::styled(BAR, tint.fg(palette.comment)));
        spans.push(Span::styled(" ", tint));
        room = content;
    }
    for span in body.spans {
        if room == 0 {
            break;
        }
        let content = if span.width() > room {
            widgets::fit(&span.content, room)
        } else {
            span.content.into_owned()
        };
        // The scalar cutoff can leave a joined glyph wider than its budget.
        // Keep the text for Ratatui to clip, without adding padding for nonexistent space.
        room = room.saturating_sub(content.width());
        spans.push(Span::styled(content, text_style.patch(span.style)));
    }
    let mut padding = " ".repeat(room);
    if framed.is_some() {
        padding.push(' ');
    }
    spans.push(Span::styled(padding, tint));
    Line::from(spans)
}

fn nearby_chars(
    chars: impl Iterator<Item = (usize, char)>,
    budget: usize,
    max_lines: usize,
) -> impl Iterator<Item = (usize, char)> {
    let mut breaks = 1..max_lines;
    chars
        .take(budget)
        .take_while(move |&(_, ch)| ch != '\n' || breaks.next().is_some())
}

fn style_cursor(row: &mut Line<'static>, byte: usize, palette: &Palette) {
    if let Some(span) = row.spans.first()
        && let Some((before, after)) = span.content.split_at_checked(byte)
        && let Some(after) = after.strip_prefix(CURSOR)
    {
        *row = Line::from(vec![
            Span::raw(before.to_owned()),
            Span::styled(
                "▏",
                Style::default()
                    .fg(palette.on_accent())
                    .bg(palette.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(after.to_owned()),
        ]);
    }
}

pub(in crate::app) fn note_editor_projection(
    editor: &NoteEditor,
    width: usize,
    height: usize,
    palette: &Palette,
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
    let (before, after) = editor.cursor_parts();
    let budget = content_width
        .saturating_mul(max_body.saturating_add(1))
        .max(1);
    let start = nearby_chars(before.char_indices().rev(), budget, max_body)
        .last()
        .map_or(before.len(), |(byte, _)| byte);
    let end = nearby_chars(after.char_indices(), budget, max_body)
        .last()
        .and_then(|(byte, ch)| byte.checked_add(ch.len_utf8()))
        .unwrap_or(0);
    // These bounds come from char_indices on the two halves of the editor text.
    let prefix = format!("{}{CURSOR}", before.split_at(start).1);
    let text = format!("{prefix}{}", after.split_at(end).0);
    let prefix_rows = comment_lines(&prefix, content_width, budget.saturating_add(1)).0;
    let cursor_row = prefix_rows.len().saturating_sub(1);
    let cursor_byte = prefix_rows
        .last()
        .and_then(|line| line.spans.first())
        .and_then(|span| span.content.strip_suffix(CURSOR))
        .map_or(0, str::len);
    let max_rows = budget.saturating_mul(2).saturating_add(1);
    let mut body = comment_lines(&text, content_width, max_rows).0;
    if let Some(row) = body.get_mut(cursor_row) {
        style_cursor(row, cursor_byte, palette);
    }
    if editor.text().is_empty() {
        let placeholder = widgets::fit("Write a comment…", content_width.saturating_sub(1));
        if let Some(row) = body.first_mut() {
            row.spans.push(Span::styled(
                placeholder,
                Style::default()
                    .fg(palette.muted)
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
                Line::styled(error.clone(), Style::default().fg(palette.deleted))
            }
            _ => Line::styled(
                heading,
                Style::default()
                    .fg(palette.comment)
                    .add_modifier(Modifier::BOLD),
            ),
        };
        rows.push(comment_card_row(heading, indent, card_width, palette));
    }
    let cursor_row = rows.len().saturating_add(visible_cursor);
    for row in visible {
        rows.push(comment_card_row(row, indent, card_width, palette));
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
            Line::styled(error, Style::default().fg(palette.deleted)),
            indent,
            card_width,
            palette,
        ));
    }
    (rows, cursor_row)
}

/// A whole comment behind the comment bar: `heading`, then `text` wrapped to the card.
pub(in crate::app) fn comment_card(
    heading: Line<'static>,
    text: &str,
    width: usize,
    palette: &Palette,
) -> Vec<Line<'static>> {
    let (indent, card_width, content_width) = comment_card_dimensions(width);
    let rows = text
        .lines()
        .count()
        .saturating_add(text.width() / content_width.max(1));
    let (body, _) = comment_lines(text, content_width, rows.saturating_add(1));
    std::iter::once(heading)
        .chain(body)
        .map(|row| comment_card_row(row, indent, card_width, palette))
        .collect()
}

pub(in crate::app) fn note_lines(
    note: &crate::app::review::Note,
    width: usize,
    height: usize,
    palette: &Palette,
) -> Vec<Line<'static>> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let (indent, card_width, content_width) = comment_card_dimensions(width);
    let card_height = (height / 2).saturating_add(1).clamp(3, 10).min(height);
    let framed = card_width >= 4 && card_height >= 3;
    // The heading and a possible "read more" row take two rows of a framed block.
    let (body, clipped) = comment_lines(
        &note.text,
        content_width,
        card_height
            .saturating_sub(if framed { 2 } else { 0 })
            .max(1),
    );
    let stale = note.is_stale();
    let muted = palette.muted();
    let mut rows = Vec::new();
    if framed {
        let heading = if stale {
            Line::from(vec![
                Span::styled("stale · ", Style::default().fg(palette.attention)),
                Span::styled(comment_heading(&note.target), muted),
            ])
        } else {
            Line::styled(comment_heading(&note.target), muted)
        };
        rows.push(comment_card_row(heading, indent, card_width, palette));
    }
    for row in body {
        rows.push(comment_card_row(row, indent, card_width, palette));
    }
    if framed && clipped {
        rows.push(comment_card_row(
            Line::styled("… e to read more", muted),
            indent,
            card_width,
            palette,
        ));
    }
    rows
}
