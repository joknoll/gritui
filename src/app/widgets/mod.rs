//! Drawing helpers shared by every view; nothing here knows the app state.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::style;
use crate::paths::{RowKind, Tree, byte_path_label};

/// Columns before every list row's text, under the title's focus marker.
const GUTTER: &str = "  ";

#[cfg(test)]
mod tests;

pub(in crate::app) fn selection_style(active: bool) -> Style {
    if active {
        style::selected()
    } else {
        Style::default()
    }
}

/// A pane's title row: an accent `›` and title when focused, a bold title otherwise, then muted
/// details, and muted text at the right edge.
pub(in crate::app) struct Pane<'a> {
    title: &'a str,
    focused: bool,
    detail: Vec<Span<'a>>,
    right: String,
}

impl<'a> Pane<'a> {
    pub(in crate::app) const fn new(title: &'a str, focused: bool) -> Self {
        Self {
            title,
            focused,
            detail: Vec::new(),
            right: String::new(),
        }
    }

    /// Muted text after the title.
    pub(in crate::app) fn detail(mut self, text: impl Into<String>) -> Self {
        let text = text.into();
        if !text.is_empty() {
            self.detail.push(Span::styled(text, style::muted()));
        }
        self
    }

    /// Styled text after the title, such as `+1 −1`.
    pub(in crate::app) fn detail_spans(mut self, spans: Vec<Span<'a>>) -> Self {
        self.detail.extend(spans);
        self
    }

    pub(in crate::app) fn right(mut self, text: impl Into<String>) -> Self {
        self.right = text.into();
        self
    }

    /// Draws the title row and returns the area below it.
    pub(in crate::app) fn render(self, frame: &mut Frame, area: Rect) -> Rect {
        if area.height == 0 {
            return area;
        }
        let [title_row, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
        let width = usize::from(area.width);
        let right_width = if self.right.is_empty() {
            0
        } else {
            UnicodeWidthStr::width(self.right.as_str()) + 1
        };
        let detail_width = self.detail.iter().map(Span::width).sum::<usize>();
        let title_width = width
            .saturating_sub(2 + right_width + usize::from(detail_width > 0) + detail_width)
            .max(width.saturating_sub(2 + right_width).min(12));
        let mut spans = if self.focused {
            vec![
                Span::styled("› ", style::accent()),
                Span::styled(
                    fit(self.title, title_width),
                    style::accent().add_modifier(Modifier::BOLD),
                ),
            ]
        } else {
            vec![
                Span::raw(GUTTER),
                Span::styled(
                    fit(self.title, title_width),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
            ]
        };
        if !self.detail.is_empty() {
            spans.push(Span::raw(" "));
            spans.extend(self.detail);
        }
        let used = spans.iter().map(Span::width).sum::<usize>();
        if right_width > 0 && used + right_width <= width {
            spans.push(Span::raw(" ".repeat(width - used - right_width + 1)));
            spans.push(Span::styled(self.right, style::muted()));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), title_row);
        body
    }
}

/// A tinted band at the bottom of `area` for prompts, menus, inputs and the commit message: a
/// heading, then `body`. Rows that do not fit are cut from the end.
pub(in crate::app) fn sheet(frame: &mut Frame, area: Rect, heading: Line<'_>, body: Vec<Line<'_>>) {
    let wanted = u16::try_from(body.len().saturating_add(3)).unwrap_or(u16::MAX);
    let height = wanted.min(area.height);
    if height == 0 {
        return;
    }
    let band = Rect::new(area.x, area.bottom() - height, area.width, height);
    frame.render_widget(Clear, band);
    frame.render_widget(Block::default().style(style::surface()), band);
    let text = Rect::new(
        band.x.saturating_add(2),
        band.y.saturating_add(u16::from(height > 2)),
        band.width.saturating_sub(4),
        height.saturating_sub(2).max(1),
    );
    let lines = std::iter::once(heading).chain(body).collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines).style(style::surface()), text);
}

/// A sheet heading: the title in bold, then a muted detail.
pub(in crate::app) fn heading(title: &str, detail: &str) -> Line<'static> {
    let mut spans = vec![Span::styled(
        title.to_owned(),
        Style::default().add_modifier(Modifier::BOLD),
    )];
    if !detail.is_empty() {
        spans.push(Span::styled(format!("  {detail}"), style::muted()));
    }
    Line::from(spans)
}

/// The width a sheet leaves its body text in `area`.
pub(in crate::app) fn sheet_width(area: Rect) -> usize {
    usize::from(area.width.saturating_sub(4))
}

/// A numbered choice in a sheet: `› 1. Label` in the accent colour when selected, followed by a
/// muted note such as the key or what the choice does.
pub(in crate::app) fn choice(
    index: usize,
    label: &str,
    note: &str,
    selected: bool,
) -> Line<'static> {
    let number = if index < 9 {
        format!("{}. ", index + 1)
    } else {
        "   ".to_owned()
    };
    let mut spans = if selected {
        vec![
            Span::styled("› ", style::accent()),
            Span::styled(
                format!("{number}{label}"),
                style::accent().add_modifier(Modifier::BOLD),
            ),
        ]
    } else {
        vec![Span::raw("  "), Span::raw(format!("{number}{label}"))]
    };
    if !note.is_empty() {
        spans.push(Span::styled(format!("  {note}"), style::muted()));
    }
    Line::from(spans)
}

/// Greedy word wrap at display width; words longer than a line are broken. Explicit newlines
/// are kept.
pub(in crate::app) fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut used = 0;
        for word in paragraph.split(' ') {
            let word = fit(word, usize::MAX);
            let size = UnicodeWidthStr::width(word.as_str());
            if used > 0 && used + 1 + size > width {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            if used > 0 {
                line.push(' ');
                used += 1;
            }
            for ch in word.chars() {
                let columns = ch.width().unwrap_or(0);
                if used + columns > width && used > 0 {
                    lines.push(std::mem::take(&mut line));
                    used = 0;
                }
                line.push(ch);
                used += columns;
            }
        }
        lines.push(line);
    }
    lines
}

/// Splits `area` into side-by-side panes with a muted rule between them.
pub(in crate::app) fn columns(frame: &mut Frame, area: Rect, split: [Constraint; 2]) -> [Rect; 2] {
    let [left, right] = Layout::horizontal(split).spacing(3).areas(area);
    if right.width > 0 && left.width > 0 {
        let rule = Rect::new(left.right() + 1, area.y, 1, area.height);
        let lines = vec![Line::styled("│", style::faint()); usize::from(area.height)];
        frame.render_widget(Paragraph::new(lines), rule);
    }
    [left, right]
}

/// Splits `area` into stacked panes with a faint rule between them. Call it after [`columns`]:
/// the rule reaches across the gap to a neighbouring column rule and joins it with `┤` or `├`.
pub(in crate::app) fn stack(frame: &mut Frame, area: Rect, split: [Constraint; 2]) -> [Rect; 2] {
    let [top, bottom] = Layout::vertical(split).spacing(1).areas(area);
    if top.height == 0 || bottom.height == 0 || area.width == 0 {
        return [top, bottom];
    }
    let y = top.bottom();
    let faint = style::faint();
    let buffer = frame.buffer_mut();
    for x in area.left()..area.right() {
        buffer[(x, y)].set_symbol("─").set_style(faint);
    }
    // A column rule sits two cells past the pane, across one blank cell.
    let screen = buffer.area;
    if area.right() + 1 < screen.right() && buffer[(area.right() + 1, y)].symbol() == "│" {
        buffer[(area.right(), y)].set_symbol("─").set_style(faint);
        buffer[(area.right() + 1, y)]
            .set_symbol("┤")
            .set_style(faint);
    }
    if area.left() >= screen.left() + 2 && buffer[(area.left() - 2, y)].symbol() == "│" {
        buffer[(area.left() - 1, y)]
            .set_symbol("─")
            .set_style(faint);
        buffer[(area.left() - 2, y)]
            .set_symbol("├")
            .set_style(faint);
    }
    [top, bottom]
}

/// A list row: the gutter, then `spans`, filled to `width` with the selection colour when
/// `selected`.
pub(in crate::app) fn list_row(
    mut spans: Vec<Span<'static>>,
    width: usize,
    selected: bool,
) -> Line<'static> {
    spans.insert(0, Span::raw(GUTTER));
    if !selected {
        return Line::from(spans);
    }
    let used = spans.iter().map(Span::width).sum::<usize>();
    spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
    Line::from(spans).style(style::selected())
}

/// A file's change letter (`A`, `M`, `D`, …) in bold, coloured by what happened to it.
pub(in crate::app) fn change_letter(letter: char) -> Span<'static> {
    let palette = style::palette();
    let color = match letter {
        'A' | '?' => Some(palette.added),
        'M' => Some(palette.attention),
        'D' | 'U' => Some(palette.deleted),
        'R' | 'T' | 'C' => Some(palette.accent),
        _ => None,
    };
    let style = color.map_or_else(Style::default, |color| Style::default().fg(color));
    Span::styled(letter.to_string(), style.add_modifier(Modifier::BOLD))
}

/// A muted line in an empty list, such as `Working tree clean`.
pub(in crate::app) fn empty_row(text: &str) -> Line<'static> {
    Line::from(vec![
        Span::raw(GUTTER),
        Span::styled(text.to_owned(), style::muted()),
    ])
}

/// The visible rows of a path tree: directories with a muted `▸`/`▾` and a trailing `/`, files
/// after `marker`, each nested two columns per level.
pub(in crate::app) fn tree_lines<T>(
    tree: &Tree<T>,
    height: usize,
    width: usize,
    active: bool,
    marker: impl Fn(&T) -> Span<'static>,
) -> Vec<Line<'static>> {
    let (index, count) = tree.selection();
    let text_width = width.saturating_sub(GUTTER.len());
    tree.rows(viewport_start(index, count, height), height)
        .map(|row| {
            let indent = "  ".repeat(row.depth.min(text_width / 4));
            let label = byte_path_label(row.label);
            let (head, label) = match row.kind {
                RowKind::File(item) => (marker(item), label.into_owned()),
                RowKind::Directory { collapsed } => (
                    Span::styled(if collapsed { "▸" } else { "▾" }, style::muted()),
                    format!("{label}/"),
                ),
            };
            let room = text_width.saturating_sub(indent.len() + head.width() + 1);
            list_row(
                vec![
                    Span::raw(indent),
                    head,
                    Span::raw(" "),
                    Span::raw(fit(&label, room)),
                ],
                width,
                active && row.selected,
            )
        })
        .collect()
}

pub(in crate::app) fn fit(text: &str, width: usize) -> String {
    let clean: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    if UnicodeWidthStr::width(clean.as_str()) <= width {
        return clean;
    }
    if width == 0 {
        return String::new();
    }
    let mut result = String::new();
    let mut used = 0;
    for ch in clean.chars() {
        let columns = ch.width().unwrap_or(0);
        if used + columns > width - 1 {
            break;
        }
        used += columns;
        result.push(ch);
    }
    result.push('…');
    result
}

pub(in crate::app) fn fit_text(value: &str, width: usize, pad: bool) -> String {
    let mut result = fit(value, width);
    let used = UnicodeWidthStr::width(result.as_str());
    if pad {
        result.push_str(&" ".repeat(width.saturating_sub(used)));
    }
    result
}

pub(in crate::app) fn viewport_start(selected: usize, len: usize, height: usize) -> usize {
    if height == 0 || len <= height {
        0
    } else {
        selected.saturating_sub(height / 2).min(len - height)
    }
}
