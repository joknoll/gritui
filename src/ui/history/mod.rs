mod branch_review;
mod branches;
pub(in crate::app) mod commit;
pub(in crate::app) mod graph;
mod source;

use self::graph::graph_spans;

use crate::app::history::{HistoryAction, HistoryInput, PageLoad};
use crate::app::ui::{
    RenderState,
    style::Palette,
    widgets::{self, Pane, viewport_start},
};
use crate::app::{
    App,
    history::{HistoryFocus, graph::GraphRow},
};
use crate::repository::HistoryEntry;
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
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
        let Some(entry) = self.history.selected_entry() else {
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
        if self.history.branch_review.open {
            self.draw_branch_review(frame, area, render, palette);
            return;
        }
        if self.history.branches.open {
            self.draw_branches(frame, area, palette);
            return;
        }
        if self.history.detail.open {
            if self.history.detail.source_open() {
                self.draw_commit_source(frame, area, palette);
            } else if self.diff.fullscreen {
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
            self.draw_history_list(
                frame,
                list,
                unix_seconds,
                render.connected_history_graph,
                palette,
            );
            self.draw_history_sidebar(frame, sidebar, render, palette);
        } else {
            self.draw_history_list(
                frame,
                area,
                unix_seconds,
                render.connected_history_graph,
                palette,
            );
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

    fn draw_history_list(
        &self,
        frame: &mut Frame,
        area: Rect,
        now: u64,
        connected_graph: bool,
        palette: &Palette,
    ) {
        let count = self.history.rows().len();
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
            .rows()
            .iter()
            .skip(start)
            .take(visible)
            .map(|row| row.graph.cells.len())
            .max()
            .unwrap_or(1)
            .min(9)
            .min(text_width.saturating_sub(2));
        let lines = if self.history.rows().is_empty() {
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
                .rows()
                .iter()
                .enumerate()
                .skip(start)
                .take(height)
                .map(|(index, row)| {
                    widgets::list_row(
                        palette,
                        history_row(
                            &row.entry,
                            &row.graph,
                            graph_width,
                            text_width,
                            now,
                            connected_graph,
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

/// One row per commit: graph, subject, a ref hint if it fits, then relative age.
pub(in crate::app) fn history_row(
    entry: &HistoryEntry,
    graph: &GraphRow,
    graph_width: usize,
    width: usize,
    now: u64,
    connected_graph: bool,
    palette: &Palette,
) -> Vec<Span<'static>> {
    const REF_SEPARATOR: &str = "  · ";
    let mut spans = graph_spans(graph, graph_width, connected_graph, palette);
    if graph_width > 0 {
        spans.push(Span::raw(" "));
    }
    let available = width
        .saturating_sub(graph_width)
        .saturating_sub(usize::from(graph_width > 0));
    let age = relative_age(entry.time, now);
    // Keep the text budget the same for ordinary ages from `2d` to `12mo`.
    let room_with_age = available.saturating_sub(age.len().max(4)).saturating_sub(2);
    let (age, message_width) = if room_with_age >= 38 {
        (age, room_with_age)
    } else {
        (String::new(), available)
    };
    let subject = list_subject(&entry.subject, message_width);
    let mut used = UnicodeWidthStr::width(subject.as_str());
    spans.push(Span::raw(subject));
    let separator_width = UnicodeWidthStr::width(REF_SEPARATOR);
    let ref_width = message_width
        .saturating_sub(used)
        .saturating_sub(separator_width);
    if let Some(label) = ref_hint(&entry.decorations, ref_width, palette) {
        used = used
            .saturating_add(separator_width)
            .saturating_add(label.width());
        spans.push(Span::styled(REF_SEPARATOR, palette.muted()));
        spans.push(label);
    }
    let gap = available.saturating_sub(used).saturating_sub(age.len());
    spans.push(Span::raw(" ".repeat(gap)));
    if !age.is_empty() {
        spans.push(Span::styled(age, palette.muted()));
    }
    spans
}

fn list_subject(subject: &str, width: usize) -> String {
    const MAX_SUBJECT_COLUMNS: usize = 52;
    let width = width.min(MAX_SUBJECT_COLUMNS);
    let clean = widgets::fit(subject, usize::MAX);
    let subject = clean.trim();
    if UnicodeWidthStr::width(subject) <= width {
        return subject.to_owned();
    }
    let clipped = widgets::fit(subject, width);
    let Some(prefix) = clipped.strip_suffix('…') else {
        return clipped;
    };
    let rest = subject.get(prefix.len()..).unwrap_or_default();
    if prefix.ends_with(char::is_whitespace) || rest.starts_with(char::is_whitespace) {
        return format!("{}…", prefix.trim_end());
    }
    // Preserve a whole word when the break is nearby. A long word or an unspaced subject
    // still gets to use the available cells.
    if let Some((whole_words, _)) = prefix.rsplit_once(char::is_whitespace) {
        let whole_words = whole_words.trim_end();
        if UnicodeWidthStr::width(whole_words) >= width.saturating_sub(width / 5) {
            return format!("{whole_words}…");
        }
    }
    clipped
}

fn ref_hint(refs: &[String], width: usize, palette: &Palette) -> Option<Span<'static>> {
    let (first, rest) = refs.split_first()?;
    let first = widgets::fit(first, usize::MAX);
    let label = if rest.is_empty() {
        first
    } else {
        format!("{first} +{}", rest.len())
    };
    if UnicodeWidthStr::width(label.as_str()) <= width.min(24) {
        return Some(Span::styled(label, palette.accent()));
    }
    let count = if rest.is_empty() {
        "1 ref".into()
    } else {
        format!("{} refs", refs.len())
    };
    if count.len() <= width {
        return Some(Span::styled(count, palette.muted()));
    }
    None
}

fn relative_age(time: i64, now: u64) -> String {
    let age = now.saturating_sub(u64::try_from(time).unwrap_or_default());
    match age {
        0..60 => "<1m".into(),
        60..3600 => format!("{}m", age / 60),
        3600..86_400 => format!("{}h", age / 3600),
        86_400..2_592_000 => format!("{}d", age / 86_400),
        2_592_000..31_536_000 => format!("{}mo", age / 2_592_000),
        _ => format!("{}y", age / 31_536_000),
    }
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
    fn list_subject_caps_wide_rows_and_prefers_a_nearby_word_break() {
        let subject = "Bind repository sessions and complete the coherence review fixes";
        let clipped = "Bind repository sessions and complete the coherence…";
        assert_eq!(list_subject(subject, 52), clipped);
        assert_eq!(list_subject(subject, 150), clipped);
        assert_eq!(list_subject("Read the release notes", 10), "Read the…");
        assert_eq!(
            list_subject("Verify terminal cleanup", 18),
            "Verify terminal…"
        );
        assert_eq!(list_subject("Find…", 20), "Find…");
        assert_eq!(list_subject("界界界界界界", 8), "界界界…");
        assert_eq!(list_subject("Read the release notes", 0), "");
    }

    #[test]
    fn history_age_uses_short_units_and_treats_future_commits_as_recent() {
        assert_eq!(relative_age(200, 100), "<1m");
        assert_eq!(relative_age(0, 3600), "1h");
        assert_eq!(relative_age(0, 2_592_000), "1mo");
    }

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
        app.history.append_entries([entry()]);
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
        assert!(first.contains("<1m"));
        let wrap = render.history_commit_layout().unwrap().rows.as_ptr();
        assert_eq!(draw(&mut render, &ansi, 100), first);
        let later = draw(&mut render, &truecolor, 3700);
        assert!(later.contains("1h"));
        assert_eq!(render.history_commit_layout().unwrap().rows.as_ptr(), wrap);
    }

    #[test]
    fn tiny_history_panes_clip_and_keep_body_height_metrics() {
        let mut app = App::new(unopened_settings(), View::History, Instant::now());
        app.history.append_entries([entry()]);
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
