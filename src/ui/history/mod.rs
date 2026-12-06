mod branches;
pub(in crate::app) mod commit;

use crate::app::history::{HistoryAction, HistoryInput, PageLoad};
use crate::app::ui::{
    RenderState,
    style::Palette,
    widgets::{self, Pane, fit_text, viewport_start},
};
use crate::app::{
    App,
    history::{HistoryFocus, graph::GraphRow},
};
use crate::repository::HistoryEntry;
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

impl App {
    pub(in crate::app) fn draw_history_input(
        frame: &mut Frame,
        area: Rect,
        input: &HistoryInput,
        palette: &Palette,
    ) {
        let width = widgets::sheet_width(area).saturating_sub(3);
        let value = widgets::fit(&input.value, usize::MAX);
        let shown = value
            .char_indices()
            .filter_map(|(index, _)| value.get(index..))
            .find(|suffix| UnicodeWidthStr::width(*suffix) <= width)
            .unwrap_or_default();
        let line = Line::from(vec![
            Span::styled("› ", palette.accent()),
            Span::raw(shown.to_owned()),
            Span::styled("▏", palette.accent()),
        ]);
        widgets::sheet(
            palette,
            frame,
            area,
            widgets::heading(palette, input.title, ""),
            vec![Line::raw(""), line],
        );
    }

    pub(in crate::app) fn draw_history_actions(
        &self,
        frame: &mut Frame,
        area: Rect,
        selected: HistoryAction,
        palette: &Palette,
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
                    widgets::choice(
                        palette,
                        index,
                        &format!("{label:<16}"),
                        &note,
                        *action == selected,
                    )
                }),
        );
        let title = format!("Commit {}", entry.id.chars().take(8).collect::<String>());
        widgets::sheet(
            palette,
            frame,
            area,
            widgets::heading(palette, &title, &entry.subject),
            body,
        );
    }

    pub(in crate::app) fn draw_history(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut RenderState,
        unix_seconds: u64,
        palette: &Palette,
    ) {
        if self.history.branches.open {
            self.draw_branches(frame, area, palette);
            return;
        }
        if self.history.detail.open {
            if self.diff.fullscreen {
                self.draw_history_diff(frame, area, palette);
            } else if area.width < 100 {
                match self.history.detail.focus {
                    HistoryFocus::Files => self.draw_history_files(frame, area, render, palette),
                    HistoryFocus::Diff => self.draw_history_diff(frame, area, palette),
                    HistoryFocus::Commit => self.draw_history_commit(frame, area, render, palette),
                }
            } else {
                let [sidebar, diff] = widgets::columns(
                    palette,
                    frame,
                    area,
                    [Constraint::Percentage(40), Constraint::Percentage(60)],
                );
                self.draw_history_sidebar(frame, sidebar, render, palette);
                self.draw_history_diff(frame, diff, palette);
            }
            return;
        }
        if area.width >= 100 {
            let [list, sidebar] = widgets::columns(
                palette,
                frame,
                area,
                [Constraint::Percentage(60), Constraint::Percentage(40)],
            );
            self.draw_history_list(frame, list, unix_seconds, palette);
            self.draw_history_sidebar(frame, sidebar, render, palette);
        } else {
            self.draw_history_list(frame, area, unix_seconds, palette);
        }
    }

    fn draw_history_sidebar(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut RenderState,
        palette: &Palette,
    ) {
        let [commit, files] = widgets::stack(
            palette,
            frame,
            area,
            [Constraint::Percentage(50), Constraint::Percentage(50)],
        );
        self.draw_history_commit(frame, commit, render, palette);
        self.draw_history_files(frame, files, render, palette);
    }

    fn draw_history_list(&self, frame: &mut Frame, area: Rect, now: u64, palette: &Palette) {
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
        let body = Pane::new(palette, "Commits", true)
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
                palette,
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
                        palette,
                        history_row(
                            entry,
                            self.history.graph.get(index),
                            graph_width,
                            text_width,
                            now,
                            palette,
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
pub(in crate::app) fn history_row(
    entry: &HistoryEntry,
    graph: Option<&GraphRow>,
    graph_width: usize,
    width: usize,
    now: u64,
    palette: &Palette,
) -> Vec<Span<'static>> {
    let author_width = if width >= 118 { 16 } else { 0 };
    let age_width = if width >= 58 { 8 } else { 0 };
    let hash_width = if width >= 38 { 8 } else { 0 };
    let metadata_width = [author_width, age_width, hash_width]
        .into_iter()
        .filter(|width| *width > 0)
        .flat_map(|width| [width, 1])
        .sum::<usize>();
    let message_width = [metadata_width, graph_width, usize::from(graph_width > 0)]
        .into_iter()
        .try_fold(width, usize::checked_sub)
        .unwrap_or_default();
    let refs = entry.decorations.join(" ");
    let refs_width = UnicodeWidthStr::width(refs.as_str())
        .min(20)
        .min(message_width.saturating_sub(25));
    let has_refs = refs_width >= 3;
    let subject_width = if has_refs {
        [refs_width, 2]
            .into_iter()
            .try_fold(message_width, usize::checked_sub)
            .unwrap_or_default()
    } else {
        message_width
    };
    let mut spans = graph_spans(graph, graph_width, palette);
    if graph_width > 0 {
        spans.push(Span::raw(" "));
    }
    let subject = fit_text(&entry.subject, subject_width, false);
    let subject_gap = subject_width.checked_sub(UnicodeWidthStr::width(subject.as_str()));
    spans.push(Span::raw(subject));
    let refs_gap = if has_refs {
        spans.push(Span::raw("  "));
        let refs = fit_text(&refs, refs_width, false);
        let gap = refs_width.checked_sub(UnicodeWidthStr::width(refs.as_str()));
        spans.push(Span::styled(refs, palette.accent()));
        gap
    } else {
        None
    };
    spans.push(Span::raw(
        " ".repeat(subject_gap.into_iter().chain(refs_gap).sum()),
    ));
    let muted = palette.muted();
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

pub(in crate::app) fn relative_age(time: i64, now: u64) -> String {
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

pub(in crate::app) fn graph_spans(
    row: Option<&GraphRow>,
    width: usize,
    palette: &Palette,
) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let fallback = GraphRow {
        cells: vec!['●'],
        lane: 0,
    };
    let row = row.unwrap_or(&fallback);
    let node_column = row.lane.checked_mul(2);
    let node = node_column
        .and_then(|column| row.cells.get(column))
        .copied()
        .filter(|cell| matches!(cell, '●' | '◆'))
        .unwrap_or('●');
    let overflow = row.cells.len() > width;
    let visible = if overflow {
        let Some(visible @ 1..) = width.checked_sub(2) else {
            let mut spans = vec![Span::styled(
                node.to_string(),
                Style::default().fg(lane_color(row.lane, palette)),
            )];
            if width == 2 {
                spans.push(Span::raw("…"));
            }
            return spans;
        };
        visible
    } else {
        row.cells.len()
    };
    let mut spans = row
        .cells
        .iter()
        .take(visible)
        .enumerate()
        .map(|(index, cell)| {
            let lane = if *cell == '─' { row.lane } else { index / 2 };
            Span::styled(
                cell.to_string(),
                Style::default().fg(lane_color(lane, palette)),
            )
        })
        .collect::<Vec<_>>();
    if overflow {
        spans.push(Span::styled("…", palette.muted()));
        let marker = if node_column.is_none_or(|column| column >= visible) {
            node
        } else {
            ' '
        };
        spans.push(Span::styled(
            marker.to_string(),
            Style::default().fg(lane_color(row.lane, palette)),
        ));
    } else {
        spans.push(Span::raw(" ".repeat(width.saturating_sub(visible))));
    }
    spans
}

fn lane_color(lane: usize, palette: &Palette) -> Color {
    lane.checked_rem(palette.lanes.len())
        .and_then(|index| palette.lanes.get(index))
        .copied()
        .unwrap_or(palette.accent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::history::{HistoryInputKind, tests::entry};
    use crate::app::style::{ColorLevel, TerminalColors};
    use crate::app::{View, tests::unopened_settings, ui::FrameTime};
    use crate::highlight::theme_colors;
    use ratatui::{Terminal, backend::TestBackend};
    use std::time::Instant;

    #[test]
    fn narrow_history_input_keeps_the_cursor_after_the_fitting_unicode_suffix() {
        let input = HistoryInput {
            title: "Search",
            value: "界界a".into(),
            kind: HistoryInputKind::Search,
        };
        let palette = Palette::for_test();
        for (width, suffix, cursor_x) in [(9, "a", 5), (10, "界", 7)] {
            let Ok(mut terminal) = Terminal::new(TestBackend::new(width, 5));
            let Ok(_) = terminal
                .draw(|frame| App::draw_history_input(frame, frame.area(), &input, &palette));
            let buffer = terminal.backend().buffer();
            assert_eq!(
                buffer.cell((4, 3)).map(ratatui::buffer::Cell::symbol),
                Some(suffix)
            );
            assert_eq!(
                buffer
                    .cell((cursor_x, 3))
                    .map(ratatui::buffer::Cell::symbol),
                Some("▏")
            );
        }
    }

    #[test]
    fn history_redraw_uses_frame_palette_and_time_without_rewrapping() {
        let now = Instant::now();
        let mut app = App::new(unopened_settings(), View::History, now);
        app.history.entries.push(entry());
        let mut render = RenderState::default();
        let mut terminal = Terminal::new(TestBackend::new(160, 24)).unwrap();
        let truecolor = Palette::for_test();
        let ansi = Palette::new(
            TerminalColors {
                level: ColorLevel::Ansi16,
                ..TerminalColors::default()
            },
            &theme_colors(),
        );
        assert_ne!(truecolor.muted, ansi.muted);

        let mut draw = |render: &mut RenderState, palette: &Palette, unix_seconds| {
            terminal
                .draw(|frame| app.draw(frame, render, palette, FrameTime { now, unix_seconds }))
                .unwrap();
            let cells = terminal.backend().buffer().content();
            // The email appears only in the cached commit metadata.
            let at = cells.iter().find(|cell| cell.symbol() == "@").unwrap();
            assert_eq!(at.fg, palette.muted);
            cells
                .iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
        };
        let first = draw(&mut render, &truecolor, 100);
        assert!(first.contains("<1m ago"));
        let wrap = render.history_commit_layout().unwrap().rows.as_ptr();
        assert_eq!(draw(&mut render, &ansi, 100), first);
        let later = draw(&mut render, &truecolor, 3700);
        assert!(later.contains("1h ago"));
        assert_eq!(render.history_commit_layout().unwrap().rows.as_ptr(), wrap);
    }

    #[test]
    fn tiny_history_panes_clip_and_keep_body_height_metrics() {
        let mut app = App::new(unopened_settings(), View::History, Instant::now());
        app.history.entries.push(entry());
        let mut render = RenderState::default();
        let palette = Palette::for_test();
        let draw = |terminal: &mut Terminal<TestBackend>, app: &App, render: &mut RenderState| {
            let Ok(_) =
                terminal.draw(|frame| app.draw_history(frame, frame.area(), render, 0, &palette));
        };
        for (width, height, body_height) in [(1, 1, 0), (2, 2, 1), (3, 3, 2)] {
            let Ok(mut terminal) = Terminal::new(TestBackend::new(width, height));
            app.history.detail.open = false;
            draw(&mut terminal, &app, &mut render);
            app.history.detail.open = true;
            app.history.detail.focus = HistoryFocus::Commit;
            draw(&mut terminal, &app, &mut render);
            let metrics = render.take_metrics(crate::app::RenderMetrics::default());
            let (measured_height, max_scroll) = metrics.history_commit_viewport;
            assert_eq!(measured_height, body_height);
            assert!(max_scroll > 0);
            app.history.detail.focus = HistoryFocus::Files;
            draw(&mut terminal, &app, &mut render);
            let metrics = render.take_metrics(metrics);
            assert_eq!(metrics.history_tree_height, Some(body_height));
        }
    }
}
