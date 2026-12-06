use crate::app::{App, operations::CommitEditor, style, ui::widgets};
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
        let sheet_width = widgets::sheet_width(area);
        let message_width = sheet_width.saturating_sub(2);
        let mut output = Vec::new();
        if let Some(operation) = &self.operations.current
            && operation.phase.kind() == OperationKind::Commit
            && !operation.output.is_empty()
        {
            let text = String::from_utf8_lossy(&operation.output);
            output.extend(
                text.lines().rev().take(COMMIT_OUTPUT_LINES).map(|line| {
                    Line::styled(widgets::fit(line, sheet_width.max(2)), style::muted())
                }),
            );
            output.push(Line::raw(""));
            output.reverse();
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
            for (index, row) in widgets::wrap(&editor.message, message_width)
                .into_iter()
                .enumerate()
            {
                let prefix = if index == 0 {
                    Span::styled("› ", style::accent())
                } else {
                    Span::raw("  ")
                };
                message.push(Line::from(vec![prefix, Span::raw(row)]));
            }
            if let Some(last) = message.last_mut() {
                last.spans.push(cursor);
            }
        }
        // Keep the end of a long message, where the cursor is, in view.
        let room = [3, output.len()]
            .into_iter()
            .try_fold(usize::from(area.height), usize::checked_sub)
            .map_or(1, |room| room.max(1));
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
