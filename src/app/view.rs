use crate::app::notes;
use crate::app::style;
use crate::app::widgets;
use crate::app::{
    App, RenderState, View,
    history::{HistoryAction, HistoryFocus},
    notes::{DiffProjection, note_lines},
    review::Target,
    status::Focus,
};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
impl App {
    pub(crate) fn draw(&self, frame: &mut Frame, render: &mut RenderState) {
        let [header, body, activity, footer] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        self.draw_header(frame, header);
        match self.view {
            View::Status => self.draw_status(frame, body, render),
            View::History => self.draw_history(frame, body, render),
            View::Files => self.draw_source_view(frame, body),
        }
        self.draw_activity(frame, activity);
        self.draw_footer(frame, footer);
        if self.chrome.help_open {
            self.draw_help(frame, render);
        }
        if let Some(editor) = &self.operations.commit_editor
            && !self.operations.commit_editor_hidden
            && self.notes.editor.is_none()
            && self.notes.chooser.is_none()
            && self.history.input.is_none()
            && self.history.action_menu.is_none()
            && !self.chrome.help_open
        {
            self.draw_editor(frame, editor);
        }
        if let Some(input) = &self.history.input {
            let area = widgets::centered_size(frame.area(), 64, 3);
            frame.render_widget(Clear, area);
            frame.render_widget(
                Paragraph::new(input.value.as_str())
                    .block(Block::default().title(input.title).borders(Borders::ALL)),
                area,
            );
        }
        if let Some(selected) = self.history.action_menu {
            let area = widgets::centered_size(
                frame.area(),
                36,
                u16::try_from(HistoryAction::ALL.len())
                    .unwrap_or(u16::MAX)
                    .saturating_add(2),
            );
            let lines = HistoryAction::ALL
                .iter()
                .enumerate()
                .map(|(index, action)| {
                    let label = match action {
                        HistoryAction::Reword => "Reword",
                        HistoryAction::Revert => "Revert",
                        HistoryAction::SoftReset => "Soft reset to selection",
                        HistoryAction::MixedReset => "Mixed reset to selection",
                    };
                    Line::styled(
                        label,
                        if index == selected {
                            style::selected()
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
            Self::draw_confirmation_prompt(frame, confirmation.title, &confirmation.prompt);
        } else if self.chrome.quit_confirmation {
            Self::draw_confirmation_prompt(frame, "Discard review", "Discard unexported feedback?");
        }
        self.draw_note_overlays(frame);
        if self.chrome.log_open {
            self.draw_operation_log(frame, render);
        }
    }

    pub(super) fn draw_diff(&self, frame: &mut Frame, area: Rect) {
        let focused = self.view == View::History && self.history.focus == HistoryFocus::Diff
            || self.view == View::Status && self.status.focus == Focus::Diff;
        let path = if self.view == View::History {
            self.history
                .diff
                .as_ref()
                .map(|(_, path)| crate::paths::stored_path_label(path))
        } else {
            self.diff
                .key
                .as_ref()
                .map(|key| crate::paths::stored_path_label(&key.path))
        };
        let title = path
            .as_deref()
            .map_or_else(|| " Diff ".into(), |path| format!(" Diff · {path} "));
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(widgets::panel_border(focused));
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
                for note in self.review.notes() {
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
                    && editor.target.diff_path() == Some(&key.path)
                {
                    rows.push_editor(editor, inner.width as usize, inner.height as usize);
                }
            }
            if rows.is_empty() {
                rows.push(Line::styled(
                    if path.is_some() {
                        "Loading diff…"
                    } else {
                        "Select a file to inspect its changes"
                    },
                    style::muted(),
                ));
            }
            rows.finish()
        };
        frame.render_widget(Paragraph::new(rows), inner);
    }
}
