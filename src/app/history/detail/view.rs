use crate::app::chrome::{panel_border, selection_style};
use crate::app::history::view::{fit_text, history_block};
use crate::path_tree::RowKind;
use crate::repository::HistoryEntry;
use crate::{
    app::{App, history::HistoryFocus, view::viewport_start},
    path_label::byte_path_label,
};
use grit_lib::repo_relpath::storage_bytes;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use unicode_width::UnicodeWidthChar;

pub(in crate::app) struct CommitLayout {
    id: String,
    decorations: Vec<String>,
    width: usize,
    text: String,
    pub(super) rows: Vec<std::ops::Range<usize>>,
}

impl App {
    pub(in crate::app::history) fn draw_history_diff(&self, frame: &mut Frame, area: Rect) {
        let current = self
            .history
            .entries
            .get(self.history.selected)
            .zip(self.history.tree.selected_file());
        if self.history.diff.as_ref().is_some_and(|(id, path)| {
            current.is_some_and(|(entry, (file, _))| {
                entry.id == *id && file == storage_bytes(path).as_ref()
            })
        }) && self.diff.file.is_some()
        {
            self.draw_diff(frame, area);
        } else {
            let text = if self.history.diff_request.is_some() {
                "Loading commit diff…"
            } else if self.history.tree.file_count() == 0 {
                "This commit has no changed files"
            } else {
                "Select a file to view its diff"
            };
            frame.render_widget(
                Paragraph::new(text)
                    .wrap(Wrap { trim: false })
                    .block(history_block(
                        "Diff".into(),
                        self.history.focus == HistoryFocus::Diff,
                    )),
                area,
            );
        }
    }

    pub(in crate::app::history) fn draw_history_commit(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut crate::app::RenderState,
    ) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(panel_border(
                self.history.detail && self.history.focus == HistoryFocus::Commit,
            ));
        let inner = block.inner(area);
        let Some(entry) = self.history.entries.get(self.history.selected) else {
            frame.render_widget(
                Paragraph::new("No commit selected").block(block.title("Commit")),
                area,
            );
            return;
        };
        let cached = &mut render.history_commit_layout;
        let width = inner.width as usize;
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
        let height = inner.height as usize;
        let max_scroll = layout.rows.len().saturating_sub(height);
        render.metrics.history_commit_viewport = (height, max_scroll);
        let scroll = self.history.commit_scroll.min(max_scroll);
        let title = if max_scroll > 0 {
            format!("Commit · {}/{}", scroll + 1, max_scroll + 1)
        } else {
            "Commit".into()
        };
        frame.render_widget(
            Paragraph::new(layout.visible_lines(scroll, height)).block(block.title(title)),
            area,
        );
    }

    pub(in crate::app::history) fn draw_history_files(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut crate::app::RenderState,
    ) {
        let height = area.height.saturating_sub(2) as usize;
        let width = area.width.saturating_sub(2) as usize;
        render.metrics.history_tree_height = Some(height);
        let (index, count) = self.history.tree.selection();
        let start = viewport_start(index, count, height);
        let lines = self
            .history
            .tree
            .rows(start, height)
            .map(|row| {
                let indent = "  ".repeat(row.depth.min(width / 2));
                let label = byte_path_label(row.label);
                let text = match row.kind {
                    RowKind::File(status) => format!("{status} {indent}{label}"),
                    RowKind::Directory { collapsed } => {
                        let marker = if collapsed { '▸' } else { '▾' };
                        format!("  {indent}{marker}{label}")
                    }
                };
                let is_file = matches!(row.kind, RowKind::File(_));
                let style = if row.selected
                    && self.history.detail
                    && self.history.focus == HistoryFocus::Files
                {
                    selection_style(true)
                } else {
                    Style::default().fg(if is_file { Color::Yellow } else { Color::Gray })
                };
                Line::styled(fit_text(&text, width, false), style)
            })
            .collect::<Vec<_>>();
        let title = format!("Files · {}", self.history.tree.file_count());
        frame.render_widget(
            Paragraph::new(lines).block(history_block(
                title,
                self.history.detail && self.history.focus == HistoryFocus::Files,
            )),
            area,
        );
    }
}

impl CommitLayout {
    pub(super) fn new(entry: &HistoryEntry, width: usize) -> Self {
        let refs = if entry.decorations.is_empty() {
            String::new()
        } else {
            format!("\nRefs: {}", entry.decorations.join(", "))
        };
        let text = format!(
            "Author: {} <{}>\nDate: {}\nCommit: {}{}\n\n{}",
            entry.author,
            entry.email,
            format_commit_date(entry.time, entry.time_offset_minutes),
            entry.id,
            refs,
            entry.message
        );
        let text = text
            .chars()
            .map(|ch| {
                if ch.is_control() && ch != '\n' {
                    ' '
                } else {
                    ch
                }
            })
            .collect();
        let mut layout = Self {
            id: entry.id.clone(),
            decorations: entry.decorations.clone(),
            width,
            text,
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
            .map(|range| Line::raw(&self.text[range.clone()]))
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
