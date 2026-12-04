//! The frame around every view: the header, the activity line, the footer and the pager.
use std::time::Duration;

use crate::app::{App, View, input::Modal, style, widgets::fit};
use crate::repository::{OperationKind, REVERT_IN_PROGRESS, RevertStatus};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use super::help::Shortcut;

/// The footer shows this many of the focused context's keys; `?` lists the rest.
const FOOTER_HINTS: usize = 6;
/// The conventional limit for a commit subject; longer ones are flagged, not refused.
const SUBJECT_LENGTH: usize = 50;

impl App {
    /// Views on the left, the repository and its branch on the right.
    pub(in crate::app) fn draw_header(&self, frame: &mut Frame, area: Rect) {
        let mut spans = vec![Span::raw(" ")];
        for (index, view) in View::ALL.iter().enumerate() {
            if index != 0 {
                spans.push(Span::raw("   "));
            }
            spans.push(if *view == self.view {
                Span::styled(view.title(), style::accent().add_modifier(Modifier::BOLD))
            } else {
                Span::styled(view.title(), style::muted())
            });
        }
        let repository = self
            .settings
            .root
            .file_name()
            .map_or_default(|name| name.to_string_lossy().into_owned());
        let mut right = vec![Span::styled(repository, style::muted())];
        if !self.status.head.is_empty() {
            right.push(Span::styled(" · ", style::muted()));
            right.push(Span::styled(self.status.head.clone(), style::accent()));
        }
        right.push(Span::raw(" "));
        frame.render_widget(Paragraph::new(spread(spans, right, area.width)), area);
    }

    /// What is running, how it ended, or the latest message, one line above the footer.
    pub(in crate::app) fn draw_activity(&self, frame: &mut Frame, area: Rect) {
        let width = usize::from(area.width);
        let mut spans = vec![Span::raw(" ")];
        let operation = self.operations.current.as_ref();
        if let Some(operation) = operation.filter(|operation| operation.active) {
            let elapsed = self
                .context
                .now
                .saturating_duration_since(operation.started);
            spans.push(style::spinner(elapsed));
            spans.push(Span::raw(" "));
            spans.extend(style::shimmer(self.running_label(operation.kind), elapsed));
            spans.push(Span::styled(
                format!(" ({} · O log)", seconds(elapsed)),
                style::muted(),
            ));
        } else if let Some(operation) = operation.filter(|operation| {
            operation.failure.is_some() && operation.failure == self.chrome.message
        }) {
            let palette = style::palette();
            spans.push(Span::styled("✗ ", Style::default().fg(palette.deleted)));
            spans.push(Span::styled(
                format!("{} failed", title_case(operation.kind.label())),
                Style::default()
                    .fg(palette.deleted)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(" · ", style::muted()));
            let message = self.chrome.message.as_deref().unwrap_or_default();
            spans.push(Span::raw(fit(message, width.saturating_sub(30))));
            spans.push(Span::styled(" (O log)", style::muted()));
        } else if let Some(message) = self.chrome.message.as_deref() {
            spans.push(Span::raw(fit(message, width.saturating_sub(2))));
        } else if self.operations.revert == RevertStatus::InProgress {
            spans.push(Span::styled(
                fit(REVERT_IN_PROGRESS, width.saturating_sub(2)),
                Style::default().fg(style::palette().attention),
            ));
        } else if let Some((operation, finished)) =
            operation.and_then(|operation| operation.finished.map(|finished| (operation, finished)))
        {
            // Preparing a commit message leaves an unfinished operation, which reports nothing.
            let (mark, color, outcome) = if operation.failure.is_some() {
                ("✗ ", style::palette().deleted, "failed")
            } else {
                ("✓ ", style::palette().added, "finished")
            };
            spans.push(Span::styled(mark, Style::default().fg(color)));
            spans.push(Span::raw(format!(
                "{} {outcome}",
                title_case(operation.kind.label())
            )));
            spans.push(Span::styled(
                format!(
                    " ({} · O log)",
                    seconds(finished.saturating_duration_since(operation.started))
                ),
                style::muted(),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn running_label(&self, kind: OperationKind) -> &'static str {
        if self.operations.preparing_commit {
            "Preparing commit"
        } else if self.operations.revert_request {
            "Reverting"
        } else {
            match kind {
                OperationKind::Commit => "Committing",
                OperationKind::Fetch => "Fetching",
                OperationKind::Push => "Pushing",
            }
        }
    }

    /// The focused context's most useful keys on the left; the selection and comments on the
    /// right.
    pub(in crate::app) fn draw_footer(&self, frame: &mut Frame, area: Rect) {
        let mut right = Vec::new();
        if self.modal() == Some(Modal::CommitEditor)
            && let Some(editor) = &self.operations.commit_editor
        {
            let subject = editor
                .message
                .lines()
                .next()
                .map_or(0, |line| line.chars().count());
            right.push(Span::styled(
                format!("subject {subject} / {SUBJECT_LENGTH}"),
                if subject > SUBJECT_LENGTH {
                    Style::default().fg(style::palette().attention)
                } else {
                    style::muted()
                },
            ));
        }
        if let Some((start, end)) = self.preview_selection() {
            let count = end - start + 1;
            right.push(Span::styled(
                format!(
                    "{count} {} selected",
                    if count == 1 { "line" } else { "lines" }
                ),
                style::muted(),
            ));
        }
        let comments = self.review.notes().len();
        if comments > 0 || self.review.dirty() {
            if !right.is_empty() {
                right.push(Span::styled(" · ", style::muted()));
            }
            right.push(Span::styled(
                "● ",
                Style::default().fg(style::palette().comment),
            ));
            let mut text = format!(
                "{comments} {}",
                if comments == 1 { "comment" } else { "comments" }
            );
            if self.review.dirty() {
                text.push_str(" · not copied");
            }
            right.push(Span::styled(text, style::muted()));
        }
        right.push(Span::raw(" "));
        let right_width = right.iter().map(Span::width).sum::<usize>();
        let budget = usize::from(area.width).saturating_sub(right_width + 2);
        let mut shortcuts = self.context_shortcuts();
        shortcuts.truncate(FOOTER_HINTS);
        // `?` opens help only when no modal layer takes the key; its hint always has room.
        let help = self.modal().is_none();
        let reserved = if help { " · ? all keys".len() } else { 0 };
        let mut left = hint_spans(&shortcuts, budget.saturating_sub(reserved));
        if help {
            if left.len() > 1 {
                left.push(Span::styled(" · ", style::muted()));
            }
            left.push(Span::styled(
                "?",
                Style::default().add_modifier(Modifier::BOLD),
            ));
            left.push(Span::styled(" all keys", style::muted()));
        }
        frame.render_widget(Paragraph::new(spread(left, right, area.width)), area);
    }

    /// The operation log over the whole screen.
    pub(in crate::app) fn draw_operation_log(
        &self,
        frame: &mut Frame,
        render: &mut crate::app::RenderState,
    ) {
        let Some(operation) = &self.operations.current else {
            return;
        };
        let output = String::from_utf8_lossy(&operation.output);
        let lines = output
            .lines()
            .map(|line| Line::raw(line.to_owned()))
            .collect();
        let title = format!("{} log", operation.kind.label());
        draw_pager(
            frame,
            frame.area(),
            &title,
            lines,
            self.chrome.log_scroll,
            render,
        );
    }
}

/// Keys in bold, actions muted, joined with ` · `; hints that do not fit within `width` are
/// left out.
pub(super) fn hint_spans(shortcuts: &[Shortcut], width: usize) -> Vec<Span<'static>> {
    let mut spans = vec![Span::raw(" ")];
    let mut used = 1;
    for hint in shortcuts {
        let separator = if used > 1 { 3 } else { 0 };
        let size = UnicodeWidthStr::width(hint.keys) + 1 + UnicodeWidthStr::width(hint.label);
        if used + separator + size > width {
            continue;
        }
        if separator > 0 {
            spans.push(Span::styled(" · ", style::muted()));
        }
        spans.push(Span::styled(
            hint.keys,
            Style::default().add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(format!(" {}", hint.label), style::muted()));
        used += separator + size;
    }
    spans
}

/// A full-screen reader: a muted title band, the text, a rule with the position, and its keys.
pub(super) fn draw_pager(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    lines: Vec<Line<'_>>,
    scroll: u16,
    render: &mut crate::app::RenderState,
) {
    let [band, body, rule, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    let maximum =
        u16::try_from(lines.len().saturating_sub(usize::from(body.height))).unwrap_or(u16::MAX);
    let scroll = scroll.min(maximum);
    render.metrics.pager_max_scroll = maximum;
    render.metrics.pager_page_height = body.height.max(1);
    frame.render_widget(Clear, area);
    let spaced: String = title
        .to_uppercase()
        .chars()
        .flat_map(|ch| [ch, ' '])
        .collect();
    let mut heading = format!("/ {spaced}  ");
    while UnicodeWidthStr::width(heading.as_str()) + 2 <= usize::from(band.width) {
        heading.push_str("/ ");
    }
    frame.render_widget(Paragraph::new(Span::styled(heading, style::muted())), band);
    frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), body);
    let percent = if maximum == 0 {
        100
    } else {
        u32::from(scroll) * 100 / u32::from(maximum)
    };
    let position = format!(" {percent}% ─");
    let line = "─".repeat(usize::from(rule.width).saturating_sub(position.len() - 2));
    frame.render_widget(
        Paragraph::new(Span::styled(format!("{line}{position}"), style::faint())),
        rule,
    );
    let hints = [
        Shortcut {
            keys: "j/k",
            label: "scroll",
        },
        Shortcut {
            keys: "pgup/pgdn",
            label: "page",
        },
        Shortcut {
            keys: "esc",
            label: "close",
        },
    ];
    frame.render_widget(
        Paragraph::new(Line::from(hint_spans(&hints, usize::from(keys.width)))),
        keys,
    );
}

/// `left` and `right` on one line, the gap between them filled.
fn spread(mut left: Vec<Span<'static>>, right: Vec<Span<'static>>, width: u16) -> Line<'static> {
    let used = left.iter().chain(&right).map(Span::width).sum::<usize>();
    left.push(Span::raw(
        " ".repeat(usize::from(width).saturating_sub(used)),
    ));
    left.extend(right);
    Line::from(left)
}

fn seconds(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    }
}

fn title_case(label: &str) -> String {
    let mut chars = label.chars();
    chars
        .next()
        .map_or_default(|first| first.to_uppercase().chain(chars).collect())
}
