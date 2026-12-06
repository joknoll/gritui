use crate::app::{App, operations::CommitEditor, style, widgets};
use crate::repository::{CommitKind, OperationKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

/// Hook output lines the commit sheet shows under the message; `O` shows all of it.
const COMMIT_OUTPUT_LINES: usize = 5;

impl App {
    /// The commit message sheet: the message with a cursor at its end, and the latest hook
    /// output of the running or failed commit.
    pub(in crate::app) fn draw_editor(&self, frame: &mut Frame, area: Rect, editor: &CommitEditor) {
        let (title, detail) = match editor.kind {
            CommitKind::Normal => {
                let count = self.status.staged_tree.file_count();
                (
                    "Commit",
                    format!(
                        "{count} staged {}",
                        if count == 1 { "file" } else { "files" }
                    ),
                )
            }
            CommitKind::Amend(_) => ("Amend", "replaces the HEAD commit".to_owned()),
        };
        let width = widgets::sheet_width(area).saturating_sub(2);
        let mut output = Vec::new();
        if let Some(operation) = &self.operations.current
            && operation.phase.kind() == OperationKind::Commit
            && !operation.output.is_empty()
        {
            let text = String::from_utf8_lossy(&operation.output);
            let lines = text.lines().collect::<Vec<_>>();
            output.push(Line::raw(""));
            output.extend(
                lines[lines.len().saturating_sub(COMMIT_OUTPUT_LINES)..]
                    .iter()
                    .map(|line| Line::styled(widgets::fit(line, width + 2), style::muted())),
            );
        }
        let cursor = Span::styled("▏", style::accent());
        let mut message = Vec::new();
        if editor.message.is_empty() {
            message.push(Line::from(vec![
                Span::styled("› ", style::accent()),
                cursor,
                Span::styled("subject, a blank line, then the body", style::muted()),
            ]));
        } else {
            let rows = widgets::wrap(&editor.message, width);
            let last = rows.len() - 1;
            for (index, row) in rows.into_iter().enumerate() {
                let mut spans = vec![if index == 0 {
                    Span::styled("› ", style::accent())
                } else {
                    Span::raw("  ")
                }];
                spans.push(Span::raw(row));
                if index == last {
                    spans.push(cursor.clone());
                }
                message.push(Line::from(spans));
            }
        }
        // Keep the end of a long message, where the cursor is, in view.
        let room = usize::from(area.height)
            .saturating_sub(3 + output.len())
            .max(1);
        let message = message.split_off(message.len().saturating_sub(room));
        let mut body = vec![Line::raw("")];
        body.extend(message);
        body.extend(output);
        widgets::sheet(frame, area, widgets::heading(title, &detail), body);
    }

    /// A yes/no question in a sheet.
    pub(in crate::app) fn draw_confirmation_prompt(
        frame: &mut Frame,
        area: Rect,
        title: &str,
        prompt: &str,
    ) {
        let mut body = widgets::wrap(prompt, widgets::sheet_width(area))
            .into_iter()
            .map(Line::raw)
            .collect::<Vec<_>>();
        body.push(Line::raw(""));
        body.push(widgets::choice(0, "Yes", "(y)", true));
        body.push(widgets::choice(1, "No", "(n)", false));
        widgets::sheet(frame, area, widgets::heading(title, ""), body);
    }
}
