use crate::app::notes;
use crate::app::style;
use crate::app::widgets;
use crate::app::{
    App, RenderState, View,
    history::{HistoryAction, HistoryFocus},
    input::Modal,
    notes::{DiffProjection, note_lines},
    review::Target,
    status::Focus,
};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::text::Span;
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;
use widgets::Pane;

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
        // Only the layer that takes keys is drawn, so sheets never stack.
        match self.modal() {
            Some(Modal::OperationLog) => self.draw_operation_log(frame, render),
            Some(Modal::Confirmation) => {
                if let Some(confirmation) = &self.operations.confirmation {
                    Self::draw_confirmation_prompt(
                        frame,
                        body,
                        confirmation.title,
                        &confirmation.prompt,
                    );
                }
            }
            Some(Modal::NoteChooser) => self.draw_note_chooser(frame, body),
            Some(Modal::HistoryInput) => self.draw_history_input(frame, body),
            Some(Modal::HistoryActions) => self.draw_history_actions(frame, body),
            Some(Modal::NoteEditor) => {
                if self
                    .notes
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.discard_confirmation)
                {
                    Self::draw_confirmation_prompt(
                        frame,
                        body,
                        "Discard comment changes",
                        "Discard unsaved comment changes?",
                    );
                }
            }
            Some(Modal::CommitEditor) => {
                if let Some(editor) = &self.operations.commit_editor {
                    self.draw_editor(frame, body, editor);
                }
            }
            Some(Modal::Help) => self.draw_help(frame, render),
            Some(Modal::QuitConfirmation) => Self::draw_confirmation_prompt(
                frame,
                body,
                "Quit without copying comments",
                "Comments changed since you last copied them with y. Quit and discard them?",
            ),
            None => {}
        }
    }

    fn draw_history_input(&self, frame: &mut Frame, area: Rect) {
        let Some(input) = &self.history.input else {
            return;
        };
        let width = widgets::sheet_width(area).saturating_sub(3);
        let value = widgets::fit(&input.value, usize::MAX);
        let shown = value
            .char_indices()
            .find(|(index, _)| UnicodeWidthStr::width(&value[*index..]) <= width)
            .map_or("", |(index, _)| &value[index..]);
        let line = Line::from(vec![
            Span::styled("› ", style::accent()),
            Span::raw(shown.to_owned()),
            Span::styled("▏", style::accent()),
        ]);
        widgets::sheet(
            frame,
            area,
            widgets::heading(input.title, ""),
            vec![Line::raw(""), line],
        );
    }

    fn draw_history_actions(&self, frame: &mut Frame, area: Rect) {
        let Some(selected) = self.history.action_menu else {
            return;
        };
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
                    widgets::choice(index, &format!("{label:<16}"), &note, index == selected)
                }),
        );
        let title = format!("Commit {}", entry.id.chars().take(8).collect::<String>());
        widgets::sheet(frame, area, widgets::heading(&title, &entry.subject), body);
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
        let mut pane = Pane::new(path.as_deref().unwrap_or("Diff"), focused);
        let mut position = Vec::new();
        if self.view == View::Status
            && let Some(key) = &self.diff.key
        {
            position.push(if key.staged { "staged" } else { "unstaged" }.to_owned());
        } else if let Some((id, _)) = &self.history.diff
            && self.view == View::History
        {
            position.push(id.chars().take(8).collect());
        }
        if let Some(diff) = &self.diff.file {
            pane = pane.detail_spans(change_counts(diff));
            let hunks = diff.hunks.len();
            if hunks > 1 {
                let current = diff
                    .lines_with_hunk()
                    .nth(self.diff.selected)
                    .map_or(0, |(_, hunk)| hunk);
                position.push(format!("hunk {} of {hunks}", current + 1));
            }
        }
        let inner = pane.right(position.join(" · ")).render(frame, area);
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
                rows.push(widgets::empty_row(if path.is_some() {
                    "Loading diff…"
                } else {
                    "Select a file to inspect its changes"
                }));
            }
            rows.finish()
        };
        frame.render_widget(Paragraph::new(rows), inner);
    }
}

/// `+added −deleted` for a diff pane title.
fn change_counts(diff: &crate::repository::FileDiff) -> Vec<Span<'static>> {
    let (mut added, mut deleted) = (0, 0);
    for line in diff.diff_lines() {
        match line.line_type {
            crate::repository::DiffLineType::Add => added += 1,
            crate::repository::DiffLineType::Delete => deleted += 1,
            crate::repository::DiffLineType::None | crate::repository::DiffLineType::Header => {}
        }
    }
    let palette = style::palette();
    let mut spans = Vec::new();
    if added > 0 {
        spans.push(Span::styled(
            format!("+{added}"),
            Style::default().fg(palette.added),
        ));
    }
    if deleted > 0 {
        if !spans.is_empty() {
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled(
            format!("−{deleted}"),
            Style::default().fg(palette.deleted),
        ));
    }
    spans
}
