use crate::app::{
    App,
    operations::CommitEditor,
    ui::{style::Palette, widgets},
};
use crate::repository::{CommitKind, OperationKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

/// Hook output lines the commit sheet shows under the message; `O` shows all of it.
const COMMIT_OUTPUT_LINES: usize = 5;
const CURSOR: char = '▏';

impl App {
    /// The commit message sheet: the message with a cursor at its end, and the latest hook
    /// output of the running or failed commit.
    pub(in crate::app) fn draw_editor(
        &self,
        frame: &mut Frame,
        area: Rect,
        editor: &CommitEditor,
        palette: &Palette,
    ) {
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
                    Line::styled(widgets::fit(line, sheet_width.max(2)), palette.muted())
                }),
            );
            output.push(Line::raw(""));
            output.reverse();
        }
        let cursor = Span::styled(CURSOR.to_string(), palette.accent());
        let mut message = Vec::new();
        let mut cursor_row = None;
        if editor.message.text().is_empty() {
            message.push(Line::from(vec![
                Span::styled("› ", palette.accent()),
                cursor,
                Span::styled("subject, a blank line, then the body", palette.muted()),
            ]));
        } else {
            // Wrap with the cursor in the text, so it lands where the wrapped text puts it.
            let (before, after) = editor.message.cursor_parts();
            let text = format!("{before}{CURSOR}{after}");
            for (index, row) in widgets::wrap(&text, message_width).into_iter().enumerate() {
                let prefix = if index == 0 {
                    Span::styled("› ", palette.accent())
                } else {
                    Span::raw("  ")
                };
                let mut spans = vec![prefix];
                match row.split_once(CURSOR) {
                    Some((left, right)) if cursor_row.is_none() => {
                        cursor_row = Some(index);
                        spans.extend([
                            Span::raw(left.to_owned()),
                            cursor.clone(),
                            Span::raw(right.to_owned()),
                        ]);
                    }
                    _ => spans.push(Span::raw(row)),
                }
                message.push(Line::from(spans));
            }
        }
        // Keep the cursor's row in view.
        let room = [3, output.len()]
            .into_iter()
            .try_fold(usize::from(area.height), usize::checked_sub)
            .map_or(1, |room| room.max(1));
        let first = (cursor_row.unwrap_or_default() + 1).saturating_sub(room);
        let mut body = vec![Line::raw("")];
        body.extend(message.into_iter().skip(first).take(room));
        body.extend(output);
        widgets::sheet(
            palette,
            frame,
            area,
            widgets::heading(palette, title, &detail),
            body,
        );
    }

    /// A yes/no question in a sheet.
    pub(in crate::app) fn draw_confirmation_prompt(
        frame: &mut Frame,
        area: Rect,
        title: &str,
        prompt: &str,
        palette: &Palette,
    ) {
        let mut body = widgets::wrap(prompt, widgets::sheet_width(area))
            .into_iter()
            .map(Line::raw)
            .collect::<Vec<_>>();
        body.push(Line::raw(""));
        body.push(widgets::choice(palette, 0, "Yes", "(y)", true));
        body.push(widgets::choice(palette, 1, "No", "(n)", false));
        widgets::sheet(
            palette,
            frame,
            area,
            widgets::heading(palette, title, ""),
            body,
        );
    }
}
