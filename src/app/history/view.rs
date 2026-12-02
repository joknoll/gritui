use super::PageLoad;
use crate::app::chrome::{fit, panel_border, selection_style};
use crate::app::{
    App,
    history::{HistoryFocus, graph::GraphRow},
    view::viewport_start,
};
use crate::repository::HistoryEntry;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use unicode_width::UnicodeWidthStr;

impl App {
    pub(in crate::app) fn draw_history(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut crate::app::RenderState,
    ) {
        if self.history.branches_open {
            self.draw_branches(frame, area);
            return;
        }
        if self.history.detail {
            if self.diff.fullscreen {
                self.draw_history_diff(frame, area);
            } else if area.width < 100 {
                match self.history.focus {
                    HistoryFocus::Files => self.draw_history_files(frame, area, render),
                    HistoryFocus::Diff => self.draw_history_diff(frame, area),
                    HistoryFocus::Commit => self.draw_history_commit(frame, area, render),
                }
            } else {
                let [sidebar, diff] =
                    Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)])
                        .areas(area);
                self.draw_history_sidebar(frame, sidebar, render);
                self.draw_history_diff(frame, diff);
            }
            return;
        }
        if area.width >= 100 {
            let [list, sidebar] =
                Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)])
                    .areas(area);
            self.draw_history_list(frame, list, render.unix_seconds);
            self.draw_history_sidebar(frame, sidebar, render);
        } else {
            self.draw_history_list(frame, area, render.unix_seconds);
        }
    }

    fn draw_history_sidebar(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut crate::app::RenderState,
    ) {
        let [commit, files] =
            Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(area);
        self.draw_history_commit(frame, commit, render);
        self.draw_history_files(frame, files, render);
    }

    fn draw_history_list(&self, frame: &mut Frame, area: Rect, now: u64) {
        let height = area.height.saturating_sub(2) as usize;
        let width = area.width.saturating_sub(2) as usize;
        let start = viewport_start(self.history.selected, self.history.entries.len(), height);
        let visible = height.min(self.history.entries.len().saturating_sub(start));
        let graph_width = self
            .history
            .graph
            .iter()
            .skip(start)
            .take(visible)
            .map(|row| row.cells.len())
            .max()
            .unwrap_or(1)
            .min(9)
            .min(width.saturating_sub(2));

        let lines = self
            .history
            .entries
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(index, entry)| {
                history_row(
                    entry,
                    self.history.graph.get(index),
                    graph_width,
                    width,
                    now,
                    index == self.history.selected,
                )
            })
            .collect::<Vec<_>>();
        let title = if self.history.page == PageLoad::Loading {
            format!("Commits · {} loaded · loading…", self.history.entries.len())
        } else if self.history.query.is_empty() {
            format!(
                "Commits · {}/{}",
                self.history
                    .selected
                    .saturating_add(1)
                    .min(self.history.entries.len()),
                self.history.entries.len()
            )
        } else {
            format!(
                "Commits · search {}/{}",
                self.history
                    .match_index
                    .saturating_add(1)
                    .min(self.history.matches.len()),
                self.history.matches.len()
            )
        };
        let lines = if self.history.entries.is_empty() {
            vec![Line::styled(
                if self.history.page == PageLoad::Loading {
                    "Loading commits…"
                } else {
                    "No commits"
                },
                Style::default().fg(Color::DarkGray),
            )]
        } else {
            lines
        };
        frame.render_widget(
            Paragraph::new(lines).block(history_block(title, true)),
            area,
        );
    }
}

pub(super) fn history_block(title: String, focused: bool) -> Block<'static> {
    Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(panel_border(focused))
}

pub(super) fn history_row(
    entry: &HistoryEntry,
    graph: Option<&GraphRow>,
    graph_width: usize,
    width: usize,
    now: u64,
    selected: bool,
) -> Line<'static> {
    let author_width = if width >= 118 { 16 } else { 0 };
    let age_width = if width >= 58 { 8 } else { 0 };
    let hash_width = if width >= 38 { 8 } else { 0 };
    let metadata_width = [author_width, age_width, hash_width]
        .into_iter()
        .filter(|width| *width > 0)
        .map(|width| width + 1)
        .sum::<usize>();
    let graph_space = graph_width + usize::from(graph_width > 0);
    let message_width = width.saturating_sub(metadata_width + graph_space);
    let refs = if entry.decorations.is_empty() {
        String::new()
    } else {
        format!("[{}]", entry.decorations.join(", "))
    };
    let refs_width = UnicodeWidthStr::width(refs.as_str())
        .min(20)
        .min(message_width.saturating_sub(25));
    let refs_width = if refs_width < 3 { 0 } else { refs_width };
    let subject_width = message_width.saturating_sub(refs_width + usize::from(refs_width > 0));
    let mut spans = graph_spans(graph, graph_width);
    if graph_width > 0 {
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(
        fit_text(&entry.subject, subject_width, true),
        Style::default().fg(Color::White),
    ));
    if refs_width > 0 {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            fit_text(&refs, refs_width, true),
            Style::default().fg(Color::Cyan),
        ));
    }
    let muted = Style::default().fg(if selected {
        Color::Gray
    } else {
        Color::DarkGray
    });
    for (value, columns) in [
        (entry.author.clone(), author_width),
        (relative_age(entry.time, now), age_width),
        (entry.id.chars().take(8).collect(), hash_width),
    ] {
        if columns > 0 {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(fit_text(&value, columns, true), muted));
        }
    }
    Line::from(spans).style(if selected {
        selection_style(true)
    } else {
        Style::default()
    })
}

pub(super) fn fit_text(value: &str, width: usize, pad: bool) -> String {
    let mut result = fit(value, width);
    let used = UnicodeWidthStr::width(result.as_str());
    if pad {
        result.push_str(&" ".repeat(width.saturating_sub(used)));
    }
    result
}

pub(super) fn relative_age(time: i64, now: u64) -> String {
    let age = now.saturating_sub(u64::try_from(time).unwrap_or_default());
    match age {
        0..60 => "<1m ago".into(),
        60..3600 => format!("{}m ago", age / 60),
        3600..86_400 => format!("{}h ago", age / 3600),
        86_400..2_592_000 => format!("{}d ago", age / 86_400),
        2_592_000..31_536_000 => format!("{}mo ago", age / 2_592_000),
        _ => format!("{}y ago", age / 31_536_000),
    }
}

pub(super) fn graph_spans(row: Option<&GraphRow>, width: usize) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let fallback = GraphRow {
        cells: vec!['●'],
        lane: 0,
    };
    let row = row.unwrap_or(&fallback);
    let node = row
        .cells
        .get(row.lane * 2)
        .copied()
        .filter(|cell| matches!(cell, '●' | '◆'))
        .unwrap_or('●');
    let overflow = row.cells.len() > width;
    if overflow && width < 3 {
        let mut spans = vec![Span::styled(
            node.to_string(),
            Style::default().fg(lane_color(row.lane)),
        )];
        if width == 2 {
            spans.push(Span::raw("…"));
        }
        return spans;
    }
    let visible = if overflow { width - 2 } else { row.cells.len() };
    let mut spans = row
        .cells
        .iter()
        .take(visible)
        .enumerate()
        .map(|(index, cell)| {
            let lane = if *cell == '─' { row.lane } else { index / 2 };
            Span::styled(cell.to_string(), Style::default().fg(lane_color(lane)))
        })
        .collect::<Vec<_>>();
    if overflow {
        spans.push(Span::styled("…", Style::default().fg(Color::DarkGray)));
        spans.push(Span::styled(
            if row.lane * 2 >= visible { node } else { ' ' }.to_string(),
            Style::default().fg(lane_color(row.lane)),
        ));
    } else {
        spans.push(Span::raw(" ".repeat(width.saturating_sub(visible))));
    }
    spans
}

fn lane_color(lane: usize) -> Color {
    const COLORS: [Color; 6] = [
        Color::Cyan,
        Color::Yellow,
        Color::Green,
        Color::Magenta,
        Color::Blue,
        Color::Red,
    ];
    COLORS[lane % COLORS.len()]
}
