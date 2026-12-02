use crate::app::notes;
use crate::app::{
    App, RenderState, View, chrome,
    history::{HistoryAction, HistoryFocus},
    notes::{DiffProjection, note_editor_cursor_row, note_editor_lines, note_lines},
    review::Target,
    status::Focus,
};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
impl App {
    pub(crate) fn draw(&self, frame: &mut Frame, render: &mut RenderState) {
        let [tabs, body, footer] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        self.draw_tabs(frame, tabs);
        match self.view {
            View::Status => self.draw_status(frame, body, render),
            View::History => self.draw_history(frame, body, render),
            View::Files => self.draw_source_view(frame, body),
        }
        self.draw_footer(frame, footer);
        self.draw_operation_drawer(frame);
        if self.chrome.help_open {
            self.draw_help(frame, render);
        }
        if let Some(editor) = &self.operations.commit_editor
            && !self.operations.commit_editor_hidden
            && self.notes.editor.is_none()
            && self.notes.chooser.is_none()
            && self.history.input.is_none()
            && self.history.actions.is_none()
            && !self.chrome.help_open
        {
            self.draw_editor(frame, editor);
        }
        if let Some(input) = &self.history.input {
            let area = centered_size(frame.area(), 64, 3);
            frame.render_widget(Clear, area);
            frame.render_widget(
                Paragraph::new(input.value.as_str())
                    .block(Block::default().title(input.title).borders(Borders::ALL)),
                area,
            );
        }
        if let Some((actions, selected)) = &self.history.actions {
            let area = centered_size(
                frame.area(),
                36,
                u16::try_from(actions.len())
                    .unwrap_or(u16::MAX)
                    .saturating_add(2),
            );
            let lines = actions
                .iter()
                .enumerate()
                .map(|(index, action)| {
                    let label = match action {
                        HistoryAction::Reword => "Reword",
                        HistoryAction::Revert => "Revert",
                        HistoryAction::Undo => "Undo last commit",
                        HistoryAction::Uncommit => "Uncommit and unstage",
                        HistoryAction::SoftReset => "Soft reset to selection",
                        HistoryAction::MixedReset => "Mixed reset to selection",
                    };
                    Line::styled(
                        label,
                        if index == *selected {
                            Style::default().bg(Color::DarkGray).fg(Color::White)
                        } else {
                            Style::default()
                        },
                    )
                })
                .collect::<Vec<_>>();
            frame.render_widget(Clear, area);
            frame.render_widget(
                Paragraph::new(lines).block(
                    Block::default()
                        .title("Commit action")
                        .borders(Borders::ALL),
                ),
                area,
            );
        }
        if let Some(confirmation) = &self.operations.confirmation {
            Self::draw_confirmation(frame, confirmation);
        } else if self.diff.discard_confirmation {
            Self::draw_confirmation_prompt(frame, "Discard review", "Discard unexported feedback?");
        }
        self.draw_note_overlays(frame);
    }

    pub(super) fn draw_diff(&self, frame: &mut Frame, area: Rect) {
        let focused = self.view == View::History && self.history.focus == HistoryFocus::Diff
            || self.view == View::Status && self.status.focus == Focus::Diff;
        let path = if self.view == View::History {
            self.history
                .diff
                .as_ref()
                .map(|(_, path)| crate::path_label::stored_path_label(path))
        } else {
            self.diff
                .key
                .as_ref()
                .map(|key| crate::path_label::stored_path_label(&key.path))
        };
        let title = path
            .as_deref()
            .map_or_else(|| " Diff ".into(), |path| format!(" Diff · {path} "));
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(chrome::panel_border(focused));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let rows = if let (Some(diff), Some(key)) = (&self.diff.file, &self.diff.key) {
            self.annotated_diff_rows(DiffProjection {
                diff,
                path: &key.path,
                syntax: &self.diff.syntax,
                emphasis: &self.diff.emphasis,
                selected: self.diff.selected,
                horizontal: self.diff.horizontal as usize,
                visual: self.diff.visual_anchor,
                focused,
                width: inner.width as usize,
                height: inner.height as usize,
            })
        } else {
            let mut rows = notes::RowProjection::new(inner.height as usize);
            rows.focus_here(0);
            if let Some(key) = &self.diff.key {
                for note in &self.review.draft.notes {
                    if matches!(&note.target, Target::File { path } if path == &key.path)
                        && self
                            .notes
                            .editor
                            .as_ref()
                            .is_none_or(|editor| editor.id != Some(note.id))
                    {
                        rows.extend(note_lines(
                            note,
                            inner.width as usize,
                            inner.height as usize,
                        ));
                    }
                }
                if let Some(editor) = &self.notes.editor
                    && matches!(&editor.target, Target::File { path } | Target::Hunk { path, .. } | Target::Lines { path, .. } if path == &key.path)
                {
                    rows.focus_here(note_editor_cursor_row(
                        editor,
                        inner.width as usize,
                        inner.height as usize,
                    ));
                    rows.extend(note_editor_lines(
                        editor,
                        inner.width as usize,
                        inner.height as usize,
                    ));
                }
            }
            if rows.is_empty() {
                rows.push(Line::styled(
                    if path.is_some() {
                        "Loading diff…"
                    } else {
                        "Select a file to inspect its changes"
                    },
                    Style::default().fg(Color::DarkGray),
                ));
            }
            rows.finish()
        };
        frame.render_widget(Paragraph::new(rows), inner);
    }
}

pub(in crate::app) fn viewport_start(selected: usize, len: usize, height: usize) -> usize {
    if height == 0 || len <= height {
        0
    } else {
        selected.saturating_sub(height / 2).min(len - height)
    }
}

pub(in crate::app) fn centered_size(area: Rect, width: u16, height: u16) -> Rect {
    let [vertical] = Layout::vertical([Constraint::Length(height.min(area.height))])
        .flex(ratatui::layout::Flex::Center)
        .areas(area);
    let [horizontal] = Layout::horizontal([Constraint::Length(width.min(area.width))])
        .flex(ratatui::layout::Flex::Center)
        .areas(vertical);
    horizontal
}
