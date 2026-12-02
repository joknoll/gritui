use crate::app::{App, View};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub(in crate::app) fn panel_border(focused: bool) -> Style {
    Style::default().fg(if focused {
        Color::Cyan
    } else {
        Color::DarkGray
    })
}

pub(in crate::app) fn selection_style(active: bool) -> Style {
    if active {
        Style::default().fg(Color::White).bg(Color::Rgb(45, 58, 72))
    } else {
        Style::default()
    }
}

pub(in crate::app) fn fit(text: &str, width: usize) -> String {
    let clean: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    if UnicodeWidthStr::width(clean.as_str()) <= width {
        return clean;
    }
    if width == 0 {
        return String::new();
    }
    let mut result = String::new();
    let mut used = 0;
    for ch in clean.chars() {
        let columns = ch.width().unwrap_or(0);
        if used + columns > width - 1 {
            break;
        }
        used += columns;
        result.push(ch);
    }
    result.push('…');
    result
}

impl App {
    pub(in crate::app) fn draw_tabs(&self, frame: &mut Frame, area: Rect) {
        let mut spans = vec![Span::raw(" ")];
        for (index, view) in View::ALL.iter().enumerate() {
            if index != 0 {
                spans.push(Span::styled("  |  ", panel_border(false)));
            }
            let style = if *view == self.view {
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                Style::default().fg(Color::Gray)
            };
            spans.push(Span::styled(
                format!("{} [{}]", view.title(), view.number()),
                style,
            ));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).block(
                Block::default()
                    .borders(Borders::BOTTOM)
                    .border_style(panel_border(false)),
            ),
            area,
        );
    }

    pub(in crate::app) fn draw_footer(&self, frame: &mut Frame, area: Rect) {
        let width = area.width as usize;
        let help_available = !self.chrome.help_open
            && (self.operations.commit_editor.is_none() || self.operations.commit_editor_hidden)
            && self.notes.editor.is_none()
            && self.operations.confirmation.is_none()
            && !self.diff.discard_confirmation
            && self.notes.chooser.is_none()
            && self.history.input.is_none()
            && self.history.actions.is_none();
        let help_width = if help_available { 9 } else { 0 };
        let mut indicators = Vec::new();
        if self.notes.editor.is_some() {
            indicators.push("COMMENT".to_owned());
        } else if let Some((start, end)) = self.preview_selection() {
            let count = end - start + 1;
            indicators.push(format!(
                "SELECT · {count} {}",
                if count == 1 { "line" } else { "lines" }
            ));
        }
        if let Some(operation) = &self.operations.current
            && operation.active
        {
            let spinner = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
            indicators.push(format!(
                "{} {} {}s",
                spinner[(self
                    .context
                    .now
                    .saturating_duration_since(operation.started)
                    .as_millis()
                    / 100) as usize
                    % spinner.len()],
                operation.kind.label(),
                self.context
                    .now
                    .saturating_duration_since(operation.started)
                    .as_secs()
            ));
        }
        if self.operations.revert == crate::repository::RevertStatus::Unmanaged
            && self
                .chrome
                .message
                .as_deref()
                .is_some_and(|text| text != crate::repository::UNMANAGED_REVERT)
        {
            indicators.push("Revert: finish outside GritUI".to_owned());
        }
        if !self.review.draft.notes.is_empty() || self.review.dirty() {
            indicators.push(format!(
                "Notes {}{}",
                self.review.draft.notes.len(),
                if self.review.dirty() { "*" } else { "" }
            ));
        }
        let status = fit(&indicators.join("  "), width.saturating_sub(10));
        let status_width = UnicodeWidthStr::width(status.as_str());
        let available = width.saturating_sub(status_width + if status.is_empty() { 0 } else { 2 });
        let mut spans = Vec::new();
        let mut used = 0;
        let message = self.chrome.message.as_deref();
        let message = message.or_else(|| {
            (self.operations.revert == crate::repository::RevertStatus::Unmanaged)
                .then_some(crate::repository::UNMANAGED_REVERT)
        });
        if let Some(message) = message {
            let message = fit(message, available.saturating_sub(help_width));
            used = UnicodeWidthStr::width(message.as_str());
            spans.push(Span::styled(message, Style::default().fg(Color::Yellow)));
        } else {
            for hint in self.context_shortcuts() {
                let label = format!("{} {}", hint.keys, hint.label);
                let size = UnicodeWidthStr::width(label.as_str());
                let gap = if used == 0 { 0 } else { 2 };
                if used + gap + size + help_width > available {
                    continue;
                }
                if gap > 0 {
                    spans.push(Span::raw("  "));
                }
                spans.push(Span::styled(
                    hint.keys,
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::styled(
                    format!(" {}", hint.label),
                    Style::default().fg(Color::Gray),
                ));
                used += gap + size;
            }
        }
        if help_available && available >= used + 8 {
            spans.push(Span::styled("  ? Help", Style::default().fg(Color::Gray)));
            used += 8;
        }
        if !status.is_empty() {
            spans.push(Span::raw(
                " ".repeat(width.saturating_sub(used + status_width)),
            ));
            spans.push(Span::styled(status, Style::default().fg(Color::Cyan)));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }
}
