use crate::app::widgets::{self, Pane};
use crate::app::{App, history::HistoryFocus, style};
use crate::repository::HistoryEntry;
use crate::repository::path::storage_bytes;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use unicode_width::UnicodeWidthChar;

/// A commit's subject, metadata and message, wrapped to a width; rows index into one text so
/// scrolling needs no re-layout.
pub(in crate::app) struct CommitLayout {
    id: String,
    decorations: Vec<String>,
    width: usize,
    text: String,
    /// Styled byte ranges that cover `text` in order.
    segments: Vec<(std::ops::Range<usize>, Style)>,
    pub(super) rows: Vec<std::ops::Range<usize>>,
}

impl App {
    pub(in crate::app::history) fn draw_history_diff(&self, frame: &mut Frame, area: Rect) {
        let current = self
            .history
            .entries
            .get(self.history.selected)
            .zip(self.history.detail.tree.selected_file());
        if self
            .diff
            .loaded()
            .and_then(crate::app::diff::LoadedDiff::commit)
            .is_some_and(|(id, path)| {
                current.is_some_and(|(entry, (file, _))| {
                    entry.id == id && file == storage_bytes(path).as_ref()
                })
            })
        {
            self.draw_diff(frame, area);
        } else {
            let text = if self.history.detail.diff_request.is_some() {
                "Loading commit diff…"
            } else if self.history.detail.tree.file_count() == 0 {
                "This commit has no changed files"
            } else {
                "Select a file to view its diff"
            };
            let body = Pane::new("Diff", self.history.detail.focus == HistoryFocus::Diff)
                .render(frame, area);
            frame.render_widget(
                Paragraph::new(widgets::empty_row(text)).wrap(Wrap { trim: false }),
                body,
            );
        }
    }

    pub(in crate::app::history) fn draw_history_commit(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut crate::app::RenderState,
    ) {
        let focused = self.history.detail.open && self.history.detail.focus == HistoryFocus::Commit;
        let Some(entry) = self.history.entries.get(self.history.selected) else {
            let body = Pane::new("Commit", focused).render(frame, area);
            frame.render_widget(
                Paragraph::new(widgets::empty_row("No commit selected")),
                body,
            );
            return;
        };
        // The pane is drawn after the layout so that its title can show the scroll position.
        let inner = Rect {
            y: area.y.saturating_add(1),
            height: area.height.saturating_sub(1),
            ..area
        };
        let cached = &mut render.history_commit_layout;
        let width = usize::from(inner.width);
        if cached
            .as_ref()
            .is_some_and(|layout| layout.id != entry.id || layout.decorations != entry.decorations)
        {
            *cached = None;
        }
        let layout = cached.get_or_insert_with(|| CommitLayout::new(entry, width));
        if layout.width != width {
            layout.wrap(width);
        }
        let height = usize::from(inner.height);
        let max_scroll = layout.rows.len().saturating_sub(height);
        render.metrics.history_commit_viewport = (height, max_scroll);
        let scroll = self.history.detail.commit_scroll.min(max_scroll);
        let position = if max_scroll > 0 {
            format!("{} of {}", scroll + 1, max_scroll + 1)
        } else {
            String::new()
        };
        let body = Pane::new("Commit", focused)
            .right(position)
            .render(frame, area);
        frame.render_widget(Paragraph::new(layout.visible_lines(scroll, height)), body);
    }

    pub(in crate::app::history) fn draw_history_files(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut crate::app::RenderState,
    ) {
        let focused = self.history.detail.open && self.history.detail.focus == HistoryFocus::Files;
        let body = Pane::new("Files", focused)
            .detail(self.history.detail.tree.file_count().to_string())
            .render(frame, area);
        let height = usize::from(body.height);
        render.metrics.history_tree_height = Some(height);
        let lines = widgets::tree_lines(
            &self.history.detail.tree,
            height,
            usize::from(body.width),
            focused,
            |&status| widgets::change_letter(status),
        );
        frame.render_widget(Paragraph::new(lines), body);
    }
}

/// Replaces control characters, which would move the cursor, with spaces.
fn clean(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch.is_control() && ch != '\n' {
                ' '
            } else {
                ch
            }
        })
        .collect()
}

impl CommitLayout {
    pub(super) fn new(entry: &HistoryEntry, width: usize) -> Self {
        let message = entry.message.trim_end();
        let (subject, body) = message
            .split_once('\n')
            .map_or((message, ""), |(subject, body)| {
                (subject, body.trim_start_matches('\n'))
            });
        let subject = if subject.is_empty() {
            entry.subject.as_str()
        } else {
            subject
        };
        let muted = style::muted();
        let mut text = String::new();
        let mut segments = Vec::new();
        let mut push = |piece: &str, style: Style| {
            let start = text.len();
            text.push_str(&clean(piece));
            segments.push((start..text.len(), style));
        };
        push(subject, Style::default().add_modifier(Modifier::BOLD));
        push(
            &format!(
                "\n{} <{}> · {}\n{}",
                entry.author,
                entry.email,
                format_commit_date(entry.time, entry.time_offset_minutes),
                entry.id
            ),
            muted,
        );
        if !entry.decorations.is_empty() {
            push(" · ", muted);
            push(&entry.decorations.join(" "), style::accent());
        }
        if !body.is_empty() {
            push(&format!("\n\n{body}"), Style::default());
        }
        let mut layout = Self {
            id: entry.id.clone(),
            decorations: entry.decorations.clone(),
            width,
            text,
            segments,
            rows: Vec::new(),
        };
        layout.wrap(width);
        layout
    }

    fn wrap(&mut self, width: usize) {
        self.width = width;
        self.rows.clear();
        let mut start = 0;
        let mut used = 0;
        for (index, ch) in self.text.char_indices() {
            if ch == '\n' {
                self.rows.push(start..index);
                start = index + 1;
                used = 0;
                continue;
            }
            let columns = UnicodeWidthChar::width(ch).unwrap_or(0);
            if used > 0 && used + columns > width.max(1) {
                self.rows.push(start..index);
                start = index;
                used = 0;
            }
            used += columns;
        }
        self.rows.push(start..self.text.len());
    }

    pub(super) fn visible_lines(&self, start: usize, height: usize) -> Vec<Line<'_>> {
        self.rows
            .iter()
            .skip(start)
            .take(height)
            .map(|row| {
                let spans = self
                    .segments
                    .iter()
                    .filter_map(|(segment, style)| {
                        let from = segment.start.max(row.start);
                        let to = segment.end.min(row.end);
                        (from < to).then(|| Span::styled(&self.text[from..to], *style))
                    })
                    .collect::<Vec<_>>();
                Line::from(spans)
            })
            .collect()
    }
}

pub(in crate::app) fn format_commit_date(seconds: i64, offset_minutes: i32) -> String {
    let local_seconds = seconds.saturating_add(i64::from(offset_minutes) * 60);
    let days = local_seconds.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}
