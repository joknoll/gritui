use super::{HistoryAction, HistoryInput, PageLoad};
use crate::app::widgets::{self, Pane, fit_text, viewport_start};
use crate::app::{
    App,
    history::{HistoryFocus, graph::GraphRow},
    style,
};
use crate::repository::HistoryEntry;
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

impl App {
    pub(in crate::app) fn draw_history_input(frame: &mut Frame, area: Rect, input: &HistoryInput) {
        let width = widgets::sheet_width(area).saturating_sub(3);
        let value = widgets::fit(&input.value, usize::MAX);
        let shown = value
            .char_indices()
            .find(|(index, _)| UnicodeWidthStr::width(&value[*index..]) <= width)
            .map_or("", |(index, _)| &value[index..]);
        let line = Line::from(vec![
            Span::styled("› ", style::accent()),
            Span::raw(shown.to_owned()),
            Span::styled("▏", style::accent()),
        ]);
        widgets::sheet(
            frame,
            area,
            widgets::heading(input.title, ""),
            vec![Line::raw(""), line],
        );
    }

    pub(in crate::app) fn draw_history_actions(
        &self,
        frame: &mut Frame,
        area: Rect,
        selected: usize,
    ) {
        let Some(entry) = self.history.entries.get(self.history.selected) else {
            return;
        };
        let branch = if self.status.head.is_empty() {
            "the branch"
        } else {
            self.status.head.as_str()
        };
        let mut body = vec![Line::raw("")];
        body.extend(
            HistoryAction::ALL
                .iter()
                .enumerate()
                .map(|(index, action)| {
                    let (label, note) = match action {
                        HistoryAction::Reword => ("Reword", "edit its message".to_owned()),
                        HistoryAction::Revert => {
                            ("Revert", "add a commit that undoes it".to_owned())
                        }
                        HistoryAction::SoftReset => (
                            "Soft reset here",
                            format!("move {branch} here, keep later changes staged"),
                        ),
                        HistoryAction::MixedReset => (
                            "Mixed reset here",
                            format!("move {branch} here, keep later changes unstaged"),
                        ),
                    };
                    widgets::choice(index, &format!("{label:<16}"), &note, index == selected)
                }),
        );
        let title = format!("Commit {}", entry.id.chars().take(8).collect::<String>());
        widgets::sheet(frame, area, widgets::heading(&title, &entry.subject), body);
    }

    pub(in crate::app) fn draw_history(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut crate::app::RenderState,
    ) {
        if self.history.branches.open {
            self.draw_branches(frame, area);
            return;
        }
        if self.history.detail.open {
            if self.diff.fullscreen {
                self.draw_history_diff(frame, area);
            } else if area.width < 100 {
                match self.history.detail.focus {
                    HistoryFocus::Files => self.draw_history_files(frame, area, render),
                    HistoryFocus::Diff => self.draw_history_diff(frame, area),
                    HistoryFocus::Commit => self.draw_history_commit(frame, area, render),
                }
            } else {
                let [sidebar, diff] = widgets::columns(
                    frame,
                    area,
                    [Constraint::Percentage(40), Constraint::Percentage(60)],
                );
                self.draw_history_sidebar(frame, sidebar, render);
                self.draw_history_diff(frame, diff);
            }
            return;
        }
        if area.width >= 100 {
            let [list, sidebar] = widgets::columns(
                frame,
                area,
                [Constraint::Percentage(60), Constraint::Percentage(40)],
            );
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
        let [commit, files] = widgets::stack(
            frame,
            area,
            [Constraint::Percentage(50), Constraint::Percentage(50)],
        );
        self.draw_history_commit(frame, commit, render);
        self.draw_history_files(frame, files, render);
    }

    fn draw_history_list(&self, frame: &mut Frame, area: Rect, now: u64) {
        let count = self.history.entries.len();
        let detail = if self.history.page == PageLoad::Loading {
            format!("{count} loaded · loading…")
        } else if self.history.query.is_empty() {
            format!(
                "{} of {count}",
                self.history.selected.saturating_add(1).min(count)
            )
        } else {
            format!(
                "search {} of {}",
                self.history
                    .match_index
                    .saturating_add(1)
                    .min(self.history.matches.len()),
                self.history.matches.len()
            )
        };
        let body = Pane::new("Commits", true)
            .detail(detail)
            .render(frame, area);
        let height = usize::from(body.height);
        let width = usize::from(body.width);
        let text_width = width.saturating_sub(2);
        let start = viewport_start(self.history.selected, count, height);
        let visible = height.min(count.saturating_sub(start));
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
            .min(text_width.saturating_sub(2));
        let lines = if self.history.entries.is_empty() {
            vec![widgets::empty_row(
                if self.history.page == PageLoad::Loading {
                    "Loading commits…"
                } else {
                    "No commits"
                },
            )]
        } else {
            self.history
                .entries
                .iter()
                .enumerate()
                .skip(start)
                .take(height)
                .map(|(index, entry)| {
                    widgets::list_row(
                        history_row(
                            entry,
                            self.history.graph.get(index),
                            graph_width,
                            text_width,
                            now,
                        ),
                        width,
                        index == self.history.selected,
                    )
                })
                .collect()
        };
        frame.render_widget(Paragraph::new(lines), body);
    }
}

/// A commit row `width` columns wide: graph, subject, refs, then as much of author, age and id
/// as fits.
pub(super) fn history_row(
    entry: &HistoryEntry,
    graph: Option<&GraphRow>,
    graph_width: usize,
    width: usize,
    now: u64,
) -> Vec<Span<'static>> {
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
    let refs = entry.decorations.join(" ");
    let refs_width = UnicodeWidthStr::width(refs.as_str())
        .min(20)
        .min(message_width.saturating_sub(25));
    let refs_width = if refs_width < 3 { 0 } else { refs_width };
    let subject_width = message_width.saturating_sub(refs_width + 2 * usize::from(refs_width > 0));
    let mut spans = graph_spans(graph, graph_width);
    if graph_width > 0 {
        spans.push(Span::raw(" "));
    }
    let subject = fit_text(&entry.subject, subject_width, false);
    let subject_used = UnicodeWidthStr::width(subject.as_str());
    spans.push(Span::raw(subject));
    let mut gap = subject_width - subject_used;
    if refs_width > 0 {
        spans.push(Span::raw("  "));
        let refs = fit_text(&refs, refs_width, false);
        gap += refs_width - UnicodeWidthStr::width(refs.as_str());
        spans.push(Span::styled(refs, style::accent()));
    }
    spans.push(Span::raw(" ".repeat(gap)));
    let muted = style::muted();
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
    spans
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
        spans.push(Span::styled("…", style::muted()));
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
    let lanes = &style::palette().lanes;
    lanes[lane % lanes.len()]
}
