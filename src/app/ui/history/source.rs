use crate::app::{
    App,
    ui::{
        files::source_spans,
        style::Palette,
        widgets::{self, Pane},
    },
};
use crate::paths::stored_path_label;
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

impl App {
    pub(super) fn draw_commit_source(&self, frame: &mut Frame, area: Rect, palette: &Palette) {
        let Some(pane) = &self.history.detail.source else {
            return;
        };
        let label = format!("{} · {}", pane.label(), stored_path_label(&pane.path));
        let body = Pane::new(palette, "Source", true)
            .detail(widgets::fit(&label, usize::MAX))
            .render(frame, area);
        let Some(lines) = pane.lines().filter(|lines| !lines.is_empty()) else {
            frame.render_widget(
                Paragraph::new(widgets::empty_row(palette, pane.message())),
                body,
            );
            return;
        };
        let height = usize::from(body.height);
        let start = widgets::viewport_start(pane.row, lines.len(), height);
        let width = usize::from(body.width).saturating_sub(8);
        let rows = lines
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(index, text)| {
                let bg = if index == pane.row {
                    palette.selection
                } else {
                    Color::Reset
                };
                let mut spans = vec![Span::styled(
                    format!("{:7} ", index.saturating_add(1)),
                    Style::default().fg(palette.muted).bg(bg),
                )];
                spans.extend(source_spans(
                    text,
                    pane.syntax(index),
                    pane.column,
                    width,
                    bg,
                    palette,
                ));
                Line::from(spans)
            })
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(rows), body);
    }
}
