//! The frame around every view: the header, the activity line, the footer and the pager.
use std::time::{Duration, Instant};

use super::{
    RenderState,
    style::{self, Palette},
    widgets::fit,
};
use crate::app::{App, View, chrome::Tone, operations::OperationPhase, state::PagerBounds};
use crate::repository::{OperationKind, REVERT_IN_PROGRESS, RevertStatus};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};
use unicode_width::UnicodeWidthStr;

mod help;
use help::Shortcut;

/// The footer shows this many of the focused context's keys; `?` lists the rest.
const FOOTER_HINTS: usize = 6;
/// The conventional limit for a commit subject; longer ones are flagged, not refused.
const SUBJECT_LENGTH: usize = 50;

impl App {
    /// Views on the left, the repository and its branch on the right.
    pub(in crate::app) fn draw_header(&self, frame: &mut Frame, area: Rect, palette: &Palette) {
        let mut spans = vec![Span::raw(" ")];
        for (index, view) in View::ALL.iter().enumerate() {
            if index != 0 {
                spans.push(Span::raw("   "));
            }
            spans.push(if *view == self.view {
                Span::styled(
                    view.title(),
                    Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                )
            } else {
                Span::styled(view.title(), palette.muted())
            });
        }
        let repository = self
            .settings
            .root
            .file_name()
            .map_or_default(|name| name.to_string_lossy().into_owned());
        let mut right = vec![Span::styled(repository, palette.muted())];
        if !self.status.head.is_empty() {
            right.push(Span::styled(" · ", palette.muted()));
            right.push(Span::styled(self.status.head.clone(), palette.accent()));
        }
        if self.view == View::Status && !self.status.tracking.is_empty() {
            right.push(Span::styled(
                format!(" · {}", self.status.tracking),
                palette.muted(),
            ));
        }
        right.push(Span::raw(" "));
        frame.render_widget(Paragraph::new(spread(spans, right, area.width)), area);
    }

    /// What is running, how it ended, or the latest message, one line above the footer.
    pub(in crate::app) fn draw_activity(
        &self,
        frame: &mut Frame,
        area: Rect,
        now: Instant,
        palette: &Palette,
    ) {
        let width = usize::from(area.width);
        let mut spans = vec![Span::raw(" ")];
        let operation = self.operations.current.as_ref();
        let notice = self.chrome.notice();
        if let Some(operation) = operation
            && let Some(label) = running_label(&operation.phase)
        {
            let elapsed = now.saturating_duration_since(operation.started);
            spans.push(style::spinner(palette, elapsed));
            spans.push(Span::raw(" "));
            spans.extend(style::shimmer(palette, label, elapsed));
            spans.push(Span::styled(
                format!(" ({} · O log)", seconds(elapsed)),
                palette.muted(),
            ));
        } else if let Some((operation, notice)) =
            operation.zip(notice).filter(|(operation, notice)| {
                notice.tone == Tone::Error
                    && operation.phase.failure() == Some(notice.text.as_str())
            })
        {
            spans.push(Span::styled("✗ ", Style::default().fg(palette.deleted)));
            spans.push(Span::styled(
                format!("{} failed", title_case(operation.phase.kind().label())),
                Style::default()
                    .fg(palette.deleted)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(" · ", palette.muted()));
            spans.push(Span::raw(fit(&notice.text, width.saturating_sub(30))));
            spans.push(Span::styled(" (O log)", palette.muted()));
        } else if let Some(notice) = notice {
            let text = fit(&notice.text, width.saturating_sub(4));
            match notice.tone {
                Tone::Info => spans.push(Span::raw(text)),
                Tone::Progress => spans.push(Span::styled(text, palette.muted())),
                Tone::Error => {
                    spans.push(Span::styled("✗ ", Style::default().fg(palette.deleted)));
                    spans.push(Span::raw(text));
                }
            }
        } else if self.operations.revert == RevertStatus::InProgress {
            spans.push(Span::styled(
                fit(REVERT_IN_PROGRESS, width.saturating_sub(2)),
                Style::default().fg(palette.attention),
            ));
        } else if let Some(operation) = operation
            && let OperationPhase::Finished { at, outcome, .. } = &operation.phase
        {
            let (mark, color, outcome) = if outcome.is_err() {
                ("✗ ", palette.deleted, "failed")
            } else {
                ("✓ ", palette.added, "finished")
            };
            spans.push(Span::styled(mark, Style::default().fg(color)));
            spans.push(Span::raw(format!(
                "{} {outcome}",
                title_case(operation.phase.kind().label())
            )));
            spans.push(Span::styled(
                format!(
                    " ({} · O log)",
                    seconds(at.saturating_duration_since(operation.started))
                ),
                palette.muted(),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    /// The focused context's most useful keys on the left; the selection and comments on the
    /// right.
    pub(in crate::app) fn draw_footer(&self, frame: &mut Frame, area: Rect, palette: &Palette) {
        let mut right = Vec::new();
        if let Some(editor) = self.commit_editor() {
            let subject = editor
                .message
                .text()
                .lines()
                .next()
                .map_or(0, |line| line.chars().count());
            right.push(Span::styled(
                format!("subject {subject} / {SUBJECT_LENGTH}"),
                if subject > SUBJECT_LENGTH {
                    Style::default().fg(palette.attention)
                } else {
                    palette.muted()
                },
            ));
        }
        if let Some((start, end)) = self.preview_selection() {
            let count = end.saturating_sub(start).saturating_add(1);
            right.push(Span::styled(
                format!(
                    "{count} {} selected",
                    if count == 1 { "line" } else { "lines" }
                ),
                palette.muted(),
            ));
        }
        let comments = self.review.notes().len();
        if comments > 0 || self.review.dirty() {
            if !right.is_empty() {
                right.push(Span::styled(" · ", palette.muted()));
            }
            right.push(Span::styled("● ", Style::default().fg(palette.comment)));
            let mut text = format!(
                "{comments} {}",
                if comments == 1 { "comment" } else { "comments" }
            );
            if self.review.dirty() {
                text.push_str(" · not copied");
            }
            right.push(Span::styled(text, palette.muted()));
        }
        right.push(Span::raw(" "));
        let right_width = right.iter().map(Span::width).sum::<usize>();
        let budget = usize::from(area.width)
            .saturating_sub(right_width)
            .saturating_sub(2);
        let mut shortcuts = self.context_shortcuts();
        shortcuts.truncate(FOOTER_HINTS);
        // Keep the historical byte budget for the full Help hint, including the separator.
        let help = !self.modal_open();
        let reserved = if help { " · ? all keys".len() } else { 0 };
        let mut left = hint_spans(&shortcuts, budget.saturating_sub(reserved), palette);
        if help {
            if left.len() > 1 {
                left.push(Span::styled(" · ", palette.muted()));
            }
            left.push(Span::styled(
                "?",
                Style::default().add_modifier(Modifier::BOLD),
            ));
            left.push(Span::styled(" all keys", palette.muted()));
        }
        frame.render_widget(Paragraph::new(spread(left, right, area.width)), area);
    }

    /// The operation log over the whole screen.
    pub(in crate::app) fn draw_operation_log(
        &self,
        frame: &mut Frame,
        render: &mut RenderState,
        scroll: u16,
        palette: &Palette,
    ) {
        let Some(operation) = &self.operations.current else {
            return;
        };
        let output = String::from_utf8_lossy(&operation.output);
        let lines = output
            .lines()
            .map(|line| Line::raw(line.to_owned()))
            .collect();
        let title = format!("{} log", operation.phase.kind().label());
        render.measurements.operation_log = Some(draw_pager(
            frame,
            frame.area(),
            &title,
            lines,
            scroll,
            palette,
        ));
    }
}

const fn running_label(phase: &OperationPhase) -> Option<&'static str> {
    Some(match phase {
        OperationPhase::PreparingCommit => "Preparing commit",
        OperationPhase::Reverting => "Reverting",
        OperationPhase::Running(OperationKind::Commit) => "Committing",
        OperationPhase::Running(OperationKind::Fetch) => "Fetching",
        OperationPhase::Running(OperationKind::Push) => "Pushing",
        OperationPhase::Finished { .. } | OperationPhase::LogOnlyCommit => return None,
    })
}

/// Keys in bold, actions muted, joined with ` · `; hints that do not fit within `width` are
/// left out.
fn hint_spans(shortcuts: &[Shortcut], width: usize, palette: &Palette) -> Vec<Span<'static>> {
    let mut spans = vec![Span::raw(" ")];
    let mut remaining = width.saturating_sub(1);
    for hint in shortcuts {
        let separator = if spans.len() > 1 { " · " } else { "" };
        let size = [separator, hint.keys, " ", hint.label]
            .into_iter()
            .map(UnicodeWidthStr::width)
            .sum();
        let Some(room) = remaining.checked_sub(size) else {
            continue;
        };
        remaining = room;
        if !separator.is_empty() {
            spans.push(Span::styled(separator, palette.muted()));
        }
        spans.push(Span::styled(
            hint.keys,
            Style::default().add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(format!(" {}", hint.label), palette.muted()));
    }
    spans
}

/// A full-screen reader: a muted title band, the text, a rule with the position, and its keys.
pub(in crate::app) fn draw_pager(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    lines: Vec<Line<'_>>,
    scroll: u16,
    palette: &Palette,
) -> PagerBounds {
    let [band, body, rule, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    let page_height = body.height.max(1);
    let maximum =
        u16::try_from(lines.len().saturating_sub(usize::from(body.height))).unwrap_or(u16::MAX);
    let scroll = scroll.min(maximum);
    frame.render_widget(Clear, area);
    let spaced: String = title
        .to_uppercase()
        .chars()
        .flat_map(|ch| [ch, ' '])
        .collect();
    let mut heading = format!("/ {spaced}  ");
    let strokes = usize::from(band.width).saturating_sub(heading.width()) / 2;
    heading.push_str(&"/ ".repeat(strokes));
    frame.render_widget(Paragraph::new(Span::styled(heading, palette.muted())), band);
    frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), body);
    let percent = u32::from(scroll)
        .saturating_mul(100)
        .checked_div(u32::from(maximum))
        .unwrap_or(100);
    let position = format!(" {percent}% ─");
    let line = "─".repeat(usize::from(rule.width).saturating_sub(position.width()));
    frame.render_widget(
        Paragraph::new(Span::styled(format!("{line}{position}"), palette.faint())),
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
        Paragraph::new(Line::from(hint_spans(
            &hints,
            usize::from(keys.width),
            palette,
        ))),
        keys,
    );
    PagerBounds {
        maximum,
        page_height,
    }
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
