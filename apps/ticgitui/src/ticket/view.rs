use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Style},
    widgets::{Block, Borders, Clear, Paragraph},
};
use ticgit_lib::Ticket;

use crate::{
    board::Board,
    view::{centered, popup, prompt},
};

use super::Screen;

pub(crate) fn draw(screen: &Screen, board: &Board, frame: &mut Frame) {
    match screen {
        Screen::Detail(id) => {
            if let Some(ticket) = board.ticket(*id) {
                draw_detail(frame, ticket);
            }
        }
        Screen::New { title } => draw_form(frame, title),
        Screen::Comment { body, .. } => prompt(frame, "Comment", body),
        Screen::Archive(_) => popup(
            frame,
            "Archive ticket",
            "Set this ticket to invalid?\n\ny confirm  n cancel",
        ),
    }
}

fn draw_detail(frame: &mut Frame, ticket: &Ticket) {
    let tags = ticket.tags.iter().cloned().collect::<Vec<_>>().join(", ");
    let dependencies = ticket
        .depends_on
        .iter()
        .map(|id| id.to_string().chars().take(6).collect::<String>())
        .collect::<Vec<_>>()
        .join(", ");
    let comments = ticket
        .comments
        .iter()
        .map(|comment| format!("{}: {}", comment.author, comment.body))
        .collect::<Vec<_>>()
        .join("\n\n");
    let body = format!(
        "{}\n{}:{}  assignee: {}  priority: {}  points: {}\ntags: {}  milestone: {}  depends on: {}\n\n{}\n\n{}\n\nEsc to close",
        ticket.id,
        ticket.status,
        ticket.state,
        ticket.assigned.as_deref().unwrap_or("-"),
        ticket
            .priority
            .map_or_else(|| "-".into(), |value| value.to_string()),
        ticket
            .points
            .map_or_else(|| "-".into(), |value| value.to_string()),
        tags,
        ticket.milestone.as_deref().unwrap_or("-"),
        dependencies,
        ticket.description.as_deref().unwrap_or("No description"),
        if comments.is_empty() {
            "Comments\nNo comments".to_owned()
        } else {
            format!("Comments\n{comments}")
        }
    );
    popup(frame, "Ticket", &body);
}

fn draw_form(frame: &mut Frame, title: &str) {
    let area = centered(frame.area(), 60, 18);
    frame.render_widget(Clear, area);
    let block = Block::default().borders(Borders::ALL).title(" New ticket ");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let sections = Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).split(inner);
    frame.render_widget(Paragraph::new(title), sections[0]);
    frame.render_widget(
        Paragraph::new("Enter create · Ctrl+e create & edit · Esc cancel")
            .style(Style::default().fg(Color::DarkGray)),
        sections[1],
    );
    frame.set_cursor_position((
        sections[0]
            .x
            .saturating_add(u16::try_from(title.chars().count()).unwrap_or(u16::MAX))
            .min(sections[0].right().saturating_sub(1)),
        sections[0].y,
    ));
}
