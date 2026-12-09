//! Drawing helpers shared by every view; nothing here knows app state.

use ratatui::{
    Frame,
    buffer::Buffer,
    layout::{Constraint, Layout, Margin, Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::style::Palette;
use crate::app::text::TextInput;
use crate::paths::{RowKind, Tree, byte_path_label};

/// Columns before every list row's text, under title's focus marker.
const GUTTER: &str = "  ";
const SHEET_MARGIN: u16 = 2;

#[cfg(test)]
mod tests;

pub(in crate::app) fn selection_style(palette: &Palette, active: bool) -> Style {
    if active {
        palette.selected()
    } else {
        Style::default()
    }
}

/// Pane's title row: accent `›` and title when focused, bold title otherwise, then
/// muted details, and muted text at right edge.
pub(in crate::app) struct Pane<'a> {
    palette: &'a Palette,
    title: &'a str,
    focused: bool,
    detail: Vec<Span<'a>>,
    right: String,
}

impl<'a> Pane<'a> {
    pub(in crate::app) const fn new(palette: &'a Palette, title: &'a str, focused: bool) -> Self {
        Self {
            palette,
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
            self.detail.push(Span::styled(text, self.palette.muted()));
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

    /// Draws title row and returns area below it.
    pub(in crate::app) fn render(self, frame: &mut Frame, area: Rect) -> Rect {
        if area.height == 0 {
            return area;
        }
        let [title_row, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
        let width = usize::from(title_row.width);
        let right_width = UnicodeWidthStr::width(self.right.as_str());
        let right_gap = usize::from(!self.right.is_empty());
        let title_room =
            remaining_width(width, [GUTTER.len(), right_gap, right_width]).unwrap_or_default();
        let detail_gap = usize::from(self.detail.iter().any(|span| span.width() > 0));
        let title_width = remaining_width(
            title_room,
            std::iter::once(detail_gap).chain(self.detail.iter().map(Span::width)),
        )
        .unwrap_or_default()
        .max(title_room.min(12));
        let mut spans = if self.focused {
            vec![
                Span::styled("› ", self.palette.accent()),
                Span::styled(
                    fit(self.title, title_width),
                    self.palette.accent().add_modifier(Modifier::BOLD),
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
        if right_gap > 0
            && let Some(gap) = remaining_width(
                width,
                std::iter::once(right_width).chain(spans.iter().map(Span::width)),
            )
            && gap >= right_gap
        {
            spans.push(Span::raw(" ".repeat(gap)));
            spans.push(Span::styled(self.right, self.palette.muted()));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), title_row);
        body
    }
}

/// Tinted band at bottom of `area` for prompts, menus, inputs and commit message:
/// heading, then `body`. Rows that do not fit are cut from end.
pub(in crate::app) fn sheet(
    palette: &Palette,
    frame: &mut Frame,
    area: Rect,
    heading: Line<'_>,
    body: Vec<Line<'_>>,
) {
    if area.is_empty() {
        return;
    }
    let height = body
        .len()
        .checked_add(3)
        .and_then(|wanted| u16::try_from(wanted).ok())
        .map_or(area.height, |wanted| wanted.min(area.height));
    let [_, band] = Layout::vertical([Constraint::Min(0), Constraint::Length(height)]).areas(area);
    frame.render_widget(Clear, band);
    frame.render_widget(Block::default().style(palette.surface()), band);
    let mut text = band.inner(Margin {
        horizontal: SHEET_MARGIN,
        vertical: u16::from(band.height > 2),
    });
    if text.is_empty() {
        return;
    }
    // With no room for vertical margins, leave only heading.
    if band.height <= 2 {
        text.height = 1;
    }
    let lines = std::iter::once(heading)
        .chain(body)
        .take(usize::from(text.height))
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines).style(palette.surface()), text);
}

/// Sheet heading: title in bold, then muted detail.
pub(in crate::app) fn heading(palette: &Palette, title: &str, detail: &str) -> Line<'static> {
    let mut spans = vec![Span::styled(
        title.to_owned(),
        Style::default().add_modifier(Modifier::BOLD),
    )];
    if !detail.is_empty() {
        spans.push(Span::styled(format!("  {detail}"), palette.muted()));
    }
    Line::from(spans)
}

/// Width sheet leaves body text in `area`.
pub(in crate::app) fn sheet_width(area: Rect) -> usize {
    usize::from(
        area.inner(Margin {
            horizontal: SHEET_MARGIN,
            vertical: 0,
        })
        .width,
    )
}

/// Sheet holding one text field under `title`.
pub(in crate::app) fn line_input(
    palette: &Palette,
    frame: &mut Frame,
    area: Rect,
    title: &str,
    input: &TextInput,
) {
    let line = input_line(palette, input, sheet_width(area));
    sheet(
        palette,
        frame,
        area,
        heading(palette, title, ""),
        vec![Line::raw(""), line],
    );
}

/// `› text` with cursor drawn where it is; text before cursor scrolls so cursor stays
/// in `width`, and text after it is cut to fit.
pub(in crate::app) fn input_line(
    palette: &Palette,
    input: &TextInput,
    width: usize,
) -> Line<'static> {
    let room = width.saturating_sub(3);
    let (before, after) = input.cursor_parts();
    let before = before
        .char_indices()
        .filter_map(|(index, _)| before.get(index..))
        .find(|suffix| suffix.width() <= room)
        .unwrap_or_default();
    let after = fit(after, room.saturating_sub(before.width()));
    Line::from(vec![
        Span::styled("› ", palette.accent()),
        Span::raw(before.to_owned()),
        Span::styled("▏", palette.accent()),
        Span::raw(after),
    ])
}

/// Numbered choice in sheet: `› 1. Label` in accent colour when selected, followed by
/// muted note such as key or what choice does.
pub(in crate::app) fn choice(
    palette: &Palette,
    index: usize,
    label: &str,
    note: &str,
    selected: bool,
) -> Line<'static> {
    const NUMBERS: [&str; 9] = [
        "1. ", "2. ", "3. ", "4. ", "5. ", "6. ", "7. ", "8. ", "9. ",
    ];
    let number = NUMBERS.get(index).copied().unwrap_or("   ");
    let mut spans = if selected {
        vec![
            Span::styled("› ", palette.accent()),
            Span::styled(
                format!("{number}{label}"),
                palette.accent().add_modifier(Modifier::BOLD),
            ),
        ]
    } else {
        vec![Span::raw("  "), Span::raw(format!("{number}{label}"))]
    };
    if !note.is_empty() {
        spans.push(Span::styled(format!("  {note}"), palette.muted()));
    }
    Line::from(spans)
}

/// Greedy word wrap at display width that keeps explicit newlines and breaks overlong words.
pub(in crate::app) fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut used = 0_usize;
        for word in paragraph.split(' ') {
            let word = clean_text(word);
            let size = UnicodeWidthStr::width(word.as_str());
            if used > 0 {
                if let Some(after_space) = used.checked_add(1).filter(|&after_space| {
                    after_space
                        .checked_add(size)
                        .is_some_and(|end| end <= width)
                }) {
                    line.push(' ');
                    used = after_space;
                } else {
                    lines.push(std::mem::take(&mut line));
                    used = 0;
                }
            }
            for grapheme in word.graphemes(true) {
                let columns = grapheme.width();
                let next = used.checked_add(columns);
                if used > 0 && next.is_none_or(|end| end > width) {
                    lines.push(std::mem::take(&mut line));
                    used = columns;
                } else {
                    used = next.unwrap_or(columns);
                }
                line.push_str(grapheme);
            }
        }
        lines.push(line);
    }
    lines
}

/// Splits `area` into side-by-side panes with muted rule between them.
pub(in crate::app) fn columns(
    palette: &Palette,
    frame: &mut Frame,
    area: Rect,
    split: [Constraint; 2],
) -> [Rect; 2] {
    let layout = Layout::horizontal(split).spacing(3);
    let [left, right] = layout.areas(area);
    if !left.is_empty() && !right.is_empty() {
        let [_, gap, _] = layout.spacers(area);
        if let Some(column) = gap.columns().nth(1) {
            draw_rule(frame.buffer_mut(), column, "│", palette.faint());
        }
    }
    [left, right]
}

/// Splits `area` into stacked panes with faint rule between them. Call it after [`columns`]:
/// rule reaches across gap to neighbouring column rule and joins it with `┤` or `├`.
pub(in crate::app) fn stack(
    palette: &Palette,
    frame: &mut Frame,
    area: Rect,
    split: [Constraint; 2],
) -> [Rect; 2] {
    let layout = Layout::vertical(split).spacing(1);
    let [top, bottom] = layout.areas(area);
    if top.is_empty() || bottom.is_empty() {
        return [top, bottom];
    }
    let [_, gap, _] = layout.spacers(area);
    let buffer = frame.buffer_mut();
    let screen = buffer.area;
    let gap = gap.intersection(screen);
    if gap.is_empty() {
        return [top, bottom];
    }
    let row = Rect { height: 1, ..gap };
    let faint = palette.faint();
    draw_rule(buffer, row, "─", faint);
    // Column rule sits two cells past pane, across one blank cell.
    join_rule(
        buffer,
        (area.right()..screen.right()).map(|x| Position::new(x, row.y)),
        "┤",
        faint,
    );
    join_rule(
        buffer,
        (screen.left()..area.left())
            .rev()
            .map(|x| Position::new(x, row.y)),
        "├",
        faint,
    );
    [top, bottom]
}

fn draw_rule(buffer: &mut Buffer, rule: Rect, symbol: &str, style: Style) {
    for position in rule.intersection(buffer.area).positions() {
        if let Some(cell) = buffer.cell_mut(position) {
            cell.set_symbol(symbol).set_style(style);
        }
    }
}

fn join_rule(
    buffer: &mut Buffer,
    mut positions: impl Iterator<Item = Position>,
    junction: &str,
    style: Style,
) {
    let (Some(bridge), Some(crossing)) = (positions.next(), positions.next()) else {
        return;
    };
    if let Some(cell) = buffer.cell_mut(crossing)
        && cell.symbol() == "│"
    {
        cell.set_symbol(junction).set_style(style);
        if let Some(cell) = buffer.cell_mut(bridge) {
            cell.set_symbol("─").set_style(style);
        }
    }
}

/// List row: gutter, then `spans`, filled to `width` with selection colour when `selected`.
pub(in crate::app) fn list_row(
    palette: &Palette,
    mut spans: Vec<Span<'static>>,
    width: usize,
    selected: bool,
) -> Line<'static> {
    spans.insert(0, Span::raw(GUTTER));
    if !selected {
        return Line::from(spans);
    }
    if let Some(padding) = remaining_width(width, spans.iter().map(Span::width)) {
        spans.push(Span::raw(" ".repeat(padding)));
    }
    Line::from(spans).style(palette.selected())
}

/// File's change letter (`A`, `M`, `D`, …) in bold, coloured by what happened to it.
pub(in crate::app) fn change_letter(palette: &Palette, letter: char) -> Span<'static> {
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

/// Muted line in empty list, such as `Working tree clean`.
pub(in crate::app) fn empty_row(palette: &Palette, text: &str) -> Line<'static> {
    Line::from(vec![
        Span::raw(GUTTER),
        Span::styled(text.to_owned(), palette.muted()),
    ])
}

/// Visible rows of path tree: directories with muted `▸`/`▾` and trailing `/`,
/// files after `marker`, each nested two columns per level.
pub(in crate::app) fn tree_lines<T>(
    palette: &Palette,
    tree: &Tree<T>,
    height: usize,
    width: usize,
    active: bool,
    marker: impl Fn(&T) -> Span<'static>,
) -> Vec<Line<'static>> {
    let (index, count) = tree.selection();
    let text_width = width.checked_sub(GUTTER.len());
    tree.rows(viewport_start(index, count, height), height)
        .map(|row| {
            let depth = text_width.map_or(0, |width| row.depth.min(width / 4));
            let indent = GUTTER.repeat(depth);
            let label = byte_path_label(row.label);
            let (head, label) = match row.kind {
                RowKind::File(item) => (marker(item), label.into_owned()),
                RowKind::Directory { collapsed } => (
                    Span::styled(if collapsed { "▸" } else { "▾" }, palette.muted()),
                    format!("{label}/"),
                ),
            };
            let room = text_width
                .and_then(|width| remaining_width(width, [indent.len(), head.width(), 1]))
                .unwrap_or_default();
            list_row(
                palette,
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

fn clean_text(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn remaining_width(width: usize, items: impl IntoIterator<Item = usize>) -> Option<usize> {
    items.into_iter().try_fold(width, usize::checked_sub)
}

pub(in crate::app) fn fit(text: &str, width: usize) -> String {
    let clean = clean_text(text);
    if UnicodeWidthStr::width(clean.as_str()) <= width {
        return clean;
    }
    let Some(mut room) = width.checked_sub(1) else {
        return String::new();
    };
    let mut result = String::new();
    for grapheme in clean.graphemes(true) {
        let Some(left) = room.checked_sub(UnicodeWidthStr::width(grapheme)) else {
            break;
        };
        room = left;
        result.push_str(grapheme);
    }
    result.push('…');
    result
}

/// Columns between tab stops in code views.
const TAB_STOP: usize = 4;

/// Code line scrolled `skip` display columns and clipped to `width`. Tabs expand to next
/// stop, control characters are dropped, and tab or wide character cut by left edge keeps its
/// visible cells as blanks. `style` gets each character's byte offset into `text`, so
/// byte-range highlights stay aligned with expanded text.
pub(in crate::app) fn code_spans(
    text: &str,
    skip: usize,
    width: usize,
    style: impl Fn(usize) -> Style,
) -> Vec<Span<'_>> {
    fn flush<'a>(text: &'a str, run: Option<(usize, usize, Style)>, spans: &mut Vec<Span<'a>>) {
        if let Some((start, end, style)) = run
            && let Some(fragment) = text.get(start..end)
        {
            spans.push(Span::styled(fragment, style));
        }
    }
    let mut spans = Vec::new();
    // Contiguous whole characters sharing one style, borrowed from `text`.
    let mut run: Option<(usize, usize, Style)> = None;
    let mut column = 0_usize;
    let mut room = width;
    for (byte, ch) in text.char_indices() {
        let cells = match ch {
            '\t' => TAB_STOP - column % TAB_STOP,
            _ if ch.is_control() => continue,
            _ => ch.width().unwrap_or(0),
        };
        let start = column;
        column = column.saturating_add(cells);
        // Zero-width character shows only when attached to visible one.
        if cells == 0 && start <= skip || cells > 0 && column <= skip {
            continue;
        }
        let end = byte.saturating_add(ch.len_utf8());
        if ch == '\t' || start < skip {
            let blank = column.saturating_sub(start.max(skip));
            let drawn = blank.min(room);
            if drawn == 0 {
                break;
            }
            flush(text, run.take(), &mut spans);
            spans.push(Span::styled(" ".repeat(drawn), style(byte)));
            room = room.saturating_sub(drawn);
            continue;
        }
        let Some(left) = room.checked_sub(cells) else {
            break;
        };
        room = left;
        let style = style(byte);
        match &mut run {
            Some((_, run_end, run_style)) if *run_end == byte && *run_style == style => {
                *run_end = end;
            }
            _ => flush(text, run.replace((byte, end, style)), &mut spans),
        }
    }
    flush(text, run, &mut spans);
    spans
}

/// `items` that fit in `height` rows around `selected`, with their indices.
pub(in crate::app) fn window<T>(
    items: &[T],
    selected: usize,
    height: usize,
) -> impl Iterator<Item = (usize, &T)> {
    items
        .iter()
        .enumerate()
        .skip(viewport_start(selected, items.len(), height))
        .take(height)
}

pub(in crate::app) fn viewport_start(selected: usize, len: usize, height: usize) -> usize {
    if height == 0 {
        return 0;
    }
    selected
        .checked_sub(height / 2)
        .zip(len.checked_sub(height))
        .map_or(0, |(centered, last)| centered.min(last))
}
