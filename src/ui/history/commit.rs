use crate::app::ui::{
    RenderState,
    style::Palette,
    widgets::{self, Pane},
};
use crate::app::{App, history::HistoryFocus};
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
    /// Semantic ranges that cover `text` in order, styled only when drawn.
    segments: Vec<(std::ops::Range<usize>, CommitText)>,
    pub(in crate::app) rows: Vec<std::ops::Range<usize>>,
}

#[derive(Clone, Copy)]
enum CommitText {
    Subject,
    Metadata,
    Decorations,
    Message,
}

impl CommitText {
    fn style(self, palette: &Palette) -> Style {
        match self {
            Self::Subject => Style::default().add_modifier(Modifier::BOLD),
            Self::Metadata => palette.muted(),
            Self::Decorations => palette.accent(),
            Self::Message => Style::default(),
        }
    }
}

impl App {
    pub(in crate::app) fn draw_history_diff(
        &self,
        frame: &mut Frame,
        area: Rect,
        palette: &Palette,
    ) {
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
            self.draw_diff(frame, area, palette);
        } else {
            let text = if self.history.detail.diff_request.is_some() {
                "Loading commit diff…"
            } else if self.history.detail.tree.file_count() == 0 {
                "This commit has no changed files"
            } else {
                "Select a file to view its diff"
            };
            let body = Pane::new(
                palette,
                "Diff",
                self.history.detail.focus == HistoryFocus::Diff,
            )
            .render(frame, area);
            frame.render_widget(
                Paragraph::new(widgets::empty_row(palette, text)).wrap(Wrap { trim: false }),
                body,
            );
        }
    }

    pub(in crate::app) fn draw_history_commit(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut RenderState,
        palette: &Palette,
    ) {
        let focused = self.history.detail.open && self.history.detail.focus == HistoryFocus::Commit;
        let Some(entry) = self.history.entries.get(self.history.selected) else {
            let body = Pane::new(palette, "Commit", focused).render(frame, area);
            frame.render_widget(
                Paragraph::new(widgets::empty_row(palette, "No commit selected")),
                body,
            );
            return;
        };
        // The pane is drawn after the layout so that its title can show the scroll position.
        let width = usize::from(area.width);
        let height = usize::from(area.height.saturating_sub(1));
        let cached = &mut render.history_commit_layout;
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
        let max_scroll = layout.rows.len().saturating_sub(height);
        render.measurements.history_commit_viewport = Some((height, max_scroll));
        let scroll = self.history.detail.commit_scroll.min(max_scroll);
        let position = match (scroll.checked_add(1), max_scroll.checked_add(1)) {
            (Some(current), Some(total @ 2..)) => format!("{current} of {total}"),
            _ => String::new(),
        };
        let body = Pane::new(palette, "Commit", focused)
            .right(position)
            .render(frame, area);
        frame.render_widget(
            Paragraph::new(layout.visible_lines(scroll, height, palette)),
            body,
        );
    }

    pub(in crate::app) fn draw_history_files(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut RenderState,
        palette: &Palette,
    ) {
        let focused = self.history.detail.open && self.history.detail.focus == HistoryFocus::Files;
        let body = Pane::new(palette, "Files", focused)
            .detail(self.history.detail.tree.file_count().to_string())
            .render(frame, area);
        let height = usize::from(body.height);
        render.measurements.history_tree_height = Some(height);
        let lines = widgets::tree_lines(
            palette,
            &self.history.detail.tree,
            height,
            usize::from(body.width),
            focused,
            |&status| widgets::change_letter(palette, status),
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
    pub(in crate::app) fn new(entry: &HistoryEntry, width: usize) -> Self {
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
        let mut text = String::new();
        let mut segments = Vec::new();
        let mut push = |piece: &str, role: CommitText| {
            let start = text.len();
            text.push_str(&clean(piece));
            segments.push((start..text.len(), role));
        };
        push(subject, CommitText::Subject);
        push(
            &format!(
                "\n{} <{}> · {}\n{}",
                entry.author,
                entry.email,
                format_commit_date(entry.time, entry.time_offset_minutes),
                entry.id
            ),
            CommitText::Metadata,
        );
        if !entry.decorations.is_empty() {
            push(" · ", CommitText::Metadata);
            push(&entry.decorations.join(" "), CommitText::Decorations);
        }
        if !body.is_empty() {
            push(&format!("\n\n{body}"), CommitText::Message);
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
        let mut used = 0usize;
        let mut chars = self.text.char_indices();
        while let Some((index, ch)) = chars.next() {
            if ch == '\n' {
                self.rows.push(start..index);
                start = chars.offset();
                used = 0;
                continue;
            }
            let columns = UnicodeWidthChar::width(ch).unwrap_or(0);
            let next_width = used.checked_add(columns);
            if used > 0 && next_width.is_none_or(|next| next > width.max(1)) {
                self.rows.push(start..index);
                start = index;
                used = columns;
            } else {
                used = next_width.unwrap_or(columns);
            }
        }
        self.rows.push(start..self.text.len());
    }

    pub(in crate::app) fn visible_lines(
        &self,
        start: usize,
        height: usize,
        palette: &Palette,
    ) -> Vec<Line<'_>> {
        self.rows
            .iter()
            .skip(start)
            .take(height)
            .map(|row| {
                let spans = self
                    .segments
                    .iter()
                    .filter_map(|(segment, role)| {
                        let from = segment.start.max(row.start);
                        let to = segment.end.min(row.end);
                        if from >= to {
                            return None;
                        }
                        self.text
                            .get(from..to)
                            .map(|piece| Span::styled(piece, role.style(palette)))
                    })
                    .collect::<Vec<_>>();
                Line::from(spans)
            })
            .collect()
    }
}

pub(in crate::app) fn format_commit_date(seconds: i64, offset_minutes: i32) -> String {
    let date = i64::from(offset_minutes)
        .checked_mul(60)
        .and_then(|offset| {
            let local_seconds = seconds.saturating_add(offset);
            civil_date(local_seconds.div_euclid(86_400))
        });
    let Some((year, month, day)) = date else {
        return String::new();
    };
    format!("{year:04}-{month:02}-{day:02}")
}

/// Gregorian date from Unix days, using 400-year cycles that start on March 1.
fn civil_date(days: i64) -> Option<(i64, i64, i64)> {
    let march_days = days.checked_add(719_468)?;
    let era = march_days.div_euclid(146_097);
    let day_of_era = march_days.rem_euclid(146_097);
    let year_of_era = day_of_era
        .checked_sub(day_of_era / 1_460)?
        .checked_add(day_of_era / 36_524)?
        .checked_sub(day_of_era / 146_096)?
        / 365;
    let march_year = era.checked_mul(400)?.checked_add(year_of_era)?;
    let days_before_year = year_of_era
        .checked_mul(365)?
        .checked_add(year_of_era / 4)?
        .checked_sub(year_of_era / 100)?;
    let day_of_year = day_of_era.checked_sub(days_before_year)?;
    let month_from_march = day_of_year.checked_mul(5)?.checked_add(2)? / 153;
    let days_before_month = month_from_march.checked_mul(153)?.checked_add(2)? / 5;
    let day = day_of_year.checked_sub(days_before_month)?.checked_add(1)?;
    let (year, month) = if month_from_march < 10 {
        (march_year, month_from_march.checked_add(3)?)
    } else {
        (march_year.checked_add(1)?, month_from_march.checked_sub(9)?)
    };
    Some((year, month, day))
}
