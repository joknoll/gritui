use crate::app::{
    App,
    operations::{CommitEditor, Confirmation},
    widgets::centered_size,
};
use crate::repository::{CommitKind, OperationKind};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
impl App {
    pub(in crate::app) fn draw_operation_drawer(&self, frame: &mut Frame) {
        let Some(operation) = &self.operations.current else {
            return;
        };
        if !operation.drawer_open {
            return;
        }
        let full = frame.area();
        let height = (full.height / 3).max(5).min(full.height);
        let area = Rect::new(
            full.x,
            full.bottom().saturating_sub(height + 1),
            full.width,
            height,
        );
        let output = String::from_utf8_lossy(&operation.output);
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(output.as_ref())
                .scroll((operation.scroll, 0))
                .block(
                    Block::default()
                        .title(format!(
                            "{} output  [/] scroll  O close",
                            operation.kind.label()
                        ))
                        .borders(Borders::TOP),
                ),
            area,
        );
    }

    pub(in crate::app) fn draw_editor(&self, frame: &mut Frame, editor: &CommitEditor) {
        let area = centered(frame.area(), 60, 20);
        frame.render_widget(Clear, area);
        let title = match editor.kind {
            CommitKind::Normal => "Commit",
            CommitKind::Amend(_) => "Amend",
        };
        let message = if editor.message.is_empty() {
            Text::from(Line::styled(
                "type commit message...",
                Style::default().fg(Color::DarkGray),
            ))
        } else {
            Text::from(editor.message.as_str())
        };
        frame.render_widget(
            Paragraph::new(message).wrap(Wrap { trim: false }).block(
                Block::default()
                    .title(Span::styled(
                        title,
                        Style::default().add_modifier(Modifier::BOLD),
                    ))
                    .borders(Borders::ALL),
            ),
            area,
        );
        let first_line_chars = editor
            .message
            .lines()
            .next()
            .map_or(0, |line| line.chars().count());
        frame.render_widget(
            Paragraph::new(format!("───[{first_line_chars} chars]┘")).alignment(Alignment::Right),
            Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
        );
        self.draw_commit_output(frame, area);
    }

    fn draw_commit_output(&self, frame: &mut Frame, editor_area: Rect) {
        let Some(operation) = &self.operations.current else {
            return;
        };
        if operation.kind != OperationKind::Commit || operation.output.is_empty() {
            return;
        }
        let available_height = frame.area().bottom().saturating_sub(editor_area.bottom());
        if available_height < 3 {
            return;
        }
        let output = String::from_utf8_lossy(&operation.output);
        let line_count = output.lines().count().max(1);
        let height = u16::try_from(line_count.saturating_add(2).clamp(3, 8))
            .unwrap_or(8)
            .min(available_height);
        let scroll = u16::try_from(line_count.saturating_sub(height.saturating_sub(2) as usize))
            .unwrap_or(u16::MAX);
        let area = Rect::new(
            editor_area.x,
            editor_area.bottom(),
            editor_area.width,
            height,
        );
        let indicator = if operation.active {
            const SPINNER: [char; 8] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧'];
            SPINNER[(self
                .context
                .now
                .saturating_duration_since(operation.started)
                .as_millis()
                / 80) as usize
                % SPINNER.len()]
        } else {
            '×'
        };
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(output.as_ref()).scroll((scroll, 0)).block(
                Block::default()
                    .title(format!("Commit output  {indicator}"))
                    .borders(Borders::ALL),
            ),
            area,
        );
    }

    pub(in crate::app) fn draw_confirmation(frame: &mut Frame, confirmation: &Confirmation) {
        Self::draw_confirmation_prompt(frame, confirmation.title, &confirmation.prompt);
    }

    pub(in crate::app) fn draw_confirmation_prompt(frame: &mut Frame, title: &str, prompt: &str) {
        let area = centered_size(frame.area(), 64, 10);
        let block = Block::default()
            .title(Span::styled(
                format!(" {title} "),
                Style::default().fg(Color::Cyan),
            ))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan))
            .style(Style::default().bg(Color::Rgb(30, 30, 30)));
        let inner = block.inner(area);
        let [message, buttons] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(2)]).areas(inner);
        let [yes, no] = Layout::horizontal([Constraint::Length(10), Constraint::Length(10)])
            .flex(ratatui::layout::Flex::Center)
            .areas(buttons);

        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        frame.render_widget(
            Paragraph::new(prompt)
                .wrap(Wrap { trim: true })
                .alignment(Alignment::Center)
                .style(Style::default().fg(Color::White).bg(Color::Rgb(30, 30, 30))),
            message,
        );
        let button_style = Style::default().fg(Color::Gray).bg(Color::Rgb(30, 30, 30));
        let shortcut_style = button_style.add_modifier(Modifier::BOLD);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("[ ", button_style),
                Span::styled("y", shortcut_style),
                Span::styled("es ]", button_style),
            ]))
            .alignment(Alignment::Center),
            yes,
        );
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("[ ", button_style),
                Span::styled("n", shortcut_style),
                Span::styled("o ]", button_style),
            ]))
            .alignment(Alignment::Center),
            no,
        );
    }
}

fn centered(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let [vertical] = Layout::vertical([Constraint::Percentage(percent_y)])
        .flex(ratatui::layout::Flex::Center)
        .areas(area);
    let [horizontal] = Layout::horizontal([Constraint::Percentage(percent_x)])
        .flex(ratatui::layout::Flex::Center)
        .areas(vertical);
    horizontal
}
