use crate::app::widgets;
use crate::app::{App, RenderState, status::Focus, style, widgets::viewport_start};
use crate::paths::{RowKind, Tree, byte_path_label};
use crate::repository::StatusItemType;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph};
use unicode_width::UnicodeWidthStr;
impl App {
    pub(in crate::app) fn draw_status(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut RenderState,
    ) {
        if self.diff.fullscreen {
            self.draw_diff(frame, area);
            return;
        }
        let [files, diff] = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(self.settings.status_pane_percent),
                Constraint::Percentage(100 - self.settings.status_pane_percent),
            ])
            .areas(area);
        let (unstaged_height, staged_height) = match self.status.focus {
            Focus::Unstaged => (67, 33),
            Focus::Staged => (33, 67),
            Focus::Diff => (50, 50),
        };
        let [unstaged, staged] = Layout::vertical([
            Constraint::Percentage(unstaged_height),
            Constraint::Percentage(staged_height),
        ])
        .areas(files);
        render.metrics.unstaged_height = Some(usize::from(unstaged.height.saturating_sub(2)));
        render.metrics.staged_height = Some(usize::from(staged.height.saturating_sub(2)));
        self.draw_files(
            frame,
            unstaged,
            "Unstaged",
            &self.status.unstaged_tree,
            Focus::Unstaged,
        );
        self.draw_files(
            frame,
            staged,
            "Staged",
            &self.status.staged_tree,
            Focus::Staged,
        );
        self.draw_diff(frame, diff);
    }

    fn draw_files(
        &self,
        frame: &mut Frame,
        area: Rect,
        title: &str,
        tree: &Tree<StatusItemType>,
        focus: Focus,
    ) {
        let height = area.height.saturating_sub(2) as usize;
        let width = area.width.saturating_sub(2) as usize;
        let (index, count) = tree.selection();
        let start = viewport_start(index, count, height);
        let lines = tree
            .rows(start, height)
            .map(|row| {
                let indent = "  ".repeat(row.depth.min(width / 2));
                let active = self.status.focus == focus && row.selected;
                let label = byte_path_label(row.label);
                let (status, marker) = match row.kind {
                    RowKind::File(&status) => (Some(status), ' '),
                    RowKind::Directory { collapsed } => (None, if collapsed { '▸' } else { '▾' }),
                };
                let style = if active {
                    widgets::selection_style(true)
                } else {
                    status.map_or_else(Style::default, |status| {
                        Style::default().fg(status_color(status))
                    })
                };
                let mut text = status.map_or_else(
                    || format!("  {indent}{marker}{label}"),
                    |status| format!("{} {indent}{label}", status_marker(status)),
                );
                text = widgets::fit(&text, width);
                if active {
                    text.push_str(
                        &" ".repeat(width.saturating_sub(UnicodeWidthStr::width(text.as_str()))),
                    );
                }
                Line::styled(text, style)
            })
            .collect::<Vec<_>>();
        let title = format!(" {title} · {} ", tree.file_count());
        let lines = if tree.file_count() == 0 {
            vec![Line::styled(
                if focus == Focus::Staged {
                    "No staged changes"
                } else {
                    "Working tree clean"
                },
                style::muted(),
            )]
        } else {
            lines
        };
        frame.render_widget(
            Paragraph::new(lines).block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_style(widgets::panel_border(self.status.focus == focus)),
            ),
            area,
        );
    }
}

fn status_color(status: StatusItemType) -> Color {
    let palette = style::palette();
    match status {
        StatusItemType::New => palette.added,
        StatusItemType::Modified => palette.attention,
        StatusItemType::Deleted | StatusItemType::Conflicted => palette.deleted,
        StatusItemType::Renamed | StatusItemType::Typechange => palette.accent,
    }
}

fn status_marker(status: StatusItemType) -> &'static str {
    match status {
        StatusItemType::New => "A",
        StatusItemType::Modified => "M",
        StatusItemType::Deleted => "D",
        StatusItemType::Renamed => "R",
        StatusItemType::Typechange => "T",
        StatusItemType::Conflicted => "U",
    }
}
