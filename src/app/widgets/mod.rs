//! Drawing helpers shared by every view; nothing here knows the app state.

use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::style;
use crate::paths::{RowKind, Tree, byte_path_label};

/// Columns before every list row's text, under the title's focus marker.
const GUTTER: &str = "  ";

#[cfg(test)]
mod tests;

pub(in crate::app) fn panel_border(focused: bool) -> Style {
    if focused {
        style::accent()
    } else {
        style::faint()
    }
}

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
    pub(in crate::app) fn new(title: &'a str, focused: bool) -> Self {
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

/// Splits `area` into stacked panes with a blank row between them.
pub(in crate::app) fn stack(area: Rect, split: [Constraint; 2]) -> [Rect; 2] {
    Layout::vertical(split).spacing(1).areas(area)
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

pub(in crate::app) fn centered_size(area: Rect, width: u16, height: u16) -> Rect {
    let [vertical] = Layout::vertical([Constraint::Length(height.min(area.height))])
        .flex(Flex::Center)
        .areas(area);
    let [horizontal] = Layout::horizontal([Constraint::Length(width.min(area.width))])
        .flex(Flex::Center)
        .areas(vertical);
    horizontal
}
