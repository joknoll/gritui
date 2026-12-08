//! The picker sheet: the query, then the matching values and, last, the typed text.
use ratatui::{Frame, layout::Rect, text::Line, text::Span};
use unicode_width::UnicodeWidthStr;

use super::{style::Palette, widgets};
use crate::app::picker::{Picker, Row};

pub(super) fn draw_picker(frame: &mut Frame, area: Rect, picker: &Picker, palette: &Palette) {
    let width = widgets::sheet_width(area);
    // The gutter that `list_row` adds.
    let text = width.saturating_sub(2);
    let mut body = vec![widgets::input_line(palette, &picker.query, width)];
    let height = usize::from(area.height.saturating_sub(4)).min(8);
    let rows = picker.rows();
    let first = widgets::viewport_start(picker.selected(), rows.len(), height);
    for (index, row) in rows.iter().enumerate().skip(first).take(height) {
        let spans = match *row {
            Row::Candidate(candidate) => {
                let Some(candidate) = picker.candidate(candidate) else {
                    continue;
                };
                let label = widgets::fit(&candidate.label, text);
                let room = text.saturating_sub(label.width() + 2);
                let mut spans = vec![Span::raw(label)];
                if !candidate.detail.is_empty() && room > 0 {
                    spans.push(Span::styled(
                        format!("  {}", widgets::fit(&candidate.detail, room)),
                        palette.muted(),
                    ));
                }
                spans
            }
            Row::Typed => {
                let typed = format!("Use \"{}\"", picker.query.text().trim());
                vec![Span::styled(widgets::fit(&typed, text), palette.accent())]
            }
        };
        body.push(widgets::list_row(
            palette,
            spans,
            width,
            index == picker.selected(),
        ));
    }
    if rows.is_empty() {
        body.push(Line::styled("Type a value", palette.muted()));
    }
    widgets::sheet(
        palette,
        frame,
        area,
        widgets::heading(palette, &picker.purpose.heading(), ""),
        body,
    );
}
