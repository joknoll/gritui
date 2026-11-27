use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Paragraph, Wrap},
};
use ticgit_lib::Ticket;
use uuid::Uuid;

use super::{Board, Column, Lane};

#[derive(Default)]
pub(crate) struct BoardHitMap(Vec<(Rect, Uuid)>);

impl BoardHitMap {
    pub(crate) fn ticket_at(&self, position: Position) -> Option<Uuid> {
        self.0
            .iter()
            .find(|(area, _)| area.contains(position))
            .map(|(_, id)| *id)
    }
}

pub(crate) fn draw(board: &Board, frame: &mut Frame, area: Rect) -> BoardHitMap {
    const WIDE_BOARD: u16 = 72;
    let mut hits = BoardHitMap::default();
    if board.backlog {
        draw_backlog(board, frame, area, &mut hits);
    } else if area.width < WIDE_BOARD {
        draw_column(board, frame, area, board.column, &mut hits);
    } else {
        let third = Constraint::Ratio(1, 3);
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([third; 3])
            .split(area);
        for (column, rect) in Column::ALL.into_iter().zip(columns.iter()) {
            draw_column(board, frame, *rect, column, &mut hits);
        }
    }
    hits
}

fn draw_backlog(board: &Board, frame: &mut Frame, area: Rect, hits: &mut BoardHitMap) {
    let tickets: Vec<_> = board.visible(Lane::Backlog).collect();
    let block = Block::default()
        .borders(Borders::TOP)
        .title(format!(" Backlog ({}) ", tickets.len()))
        .title_style(
            Style::default()
                .fg(Color::Magenta)
                .add_modifier(Modifier::BOLD),
        )
        .border_style(Style::default().fg(Color::Magenta));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let start = if board.row >= usize::from(inner.height) {
        board.row + 1 - usize::from(inner.height)
    } else {
        0
    };

    for (ticket, y) in tickets
        .into_iter()
        .skip(start)
        .zip(inner.top()..inner.bottom())
    {
        let rect = Rect {
            x: inner.x,
            y,
            width: inner.width,
            height: 1,
        };
        let selected = board.selected == Some(ticket.id);
        let owner = ticket
            .assigned
            .as_deref()
            .map_or_else(|| display_identity(&ticket.created_by), display_identity);
        let priority = ticket
            .priority
            .map_or_else(|| "  ".into(), |value| format!("P{value}"));
        let description = ticket
            .description
            .as_deref()
            .unwrap_or_default()
            .replace('\n', " ");
        let line = format!(
            " {priority:<4} {:<24} {:<16} {description}",
            ticket.title, owner
        );
        let style = if selected {
            Style::default()
                .fg(Color::White)
                .bg(Color::Rgb(35, 35, 35))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        frame.render_widget(Paragraph::new(line).style(style), rect);
        hits.0.push((rect, ticket.id));
    }
}

fn draw_column(
    board: &Board,
    frame: &mut Frame,
    area: Rect,
    column: Column,
    hits: &mut BoardHitMap,
) {
    const CARD_HEIGHT: u16 = 7;

    let color = column_color(column);
    let tickets: Vec<_> = board.visible(Lane::Column(column)).collect();
    let active = column == board.column;
    let (borders, horizontal_inset) = if column == Column::Done {
        (Borders::TOP, 2)
    } else {
        (Borders::TOP | Borders::RIGHT, 3)
    };
    let heading = Style::default().fg(color).add_modifier(if active {
        Modifier::BOLD
    } else {
        Modifier::empty()
    });
    frame.render_widget(
        Block::default()
            .borders(borders)
            .title(format!(" {} ({}) ", column.title(), tickets.len()))
            .title_style(heading)
            .border_style(Style::default().fg(color)),
        area,
    );

    let inner = Rect {
        x: area.x + 1,
        y: area.y + 2,
        width: area.width.saturating_sub(horizontal_inset),
        height: area.height.saturating_sub(2),
    };
    let capacity = usize::from((inner.height / CARD_HEIGHT).max(1));
    let start = if active && board.row >= capacity {
        board.row + 1 - capacity
    } else {
        0
    };

    for (ticket, y) in tickets
        .into_iter()
        .skip(start)
        .take(capacity)
        .zip((inner.top()..inner.bottom()).step_by(usize::from(CARD_HEIGHT)))
    {
        let rect = Rect {
            x: inner.x,
            y,
            width: inner.width,
            height: CARD_HEIGHT.min(inner.bottom() - y),
        };
        if rect.height < 3 {
            break;
        }

        draw_card(frame, rect, ticket, board, color);
        hits.0.push((rect, ticket.id));
    }
}

fn draw_card(frame: &mut Frame, rect: Rect, ticket: &Ticket, board: &Board, color: Color) {
    let selected = board.selected == Some(ticket.id);
    let border_color = if selected { Color::White } else { color };
    let card_style = if selected {
        Style::default().bg(Color::Rgb(35, 35, 35))
    } else {
        Style::default()
    };
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .title(format!(" {} ", ticket.title))
            .title_style(
                Style::default()
                    .fg(border_color)
                    .add_modifier(Modifier::BOLD),
            )
            .border_style(Style::default().fg(border_color))
            .style(card_style),
        rect,
    );

    let description = ticket
        .description
        .as_deref()
        .filter(|text| !text.is_empty())
        .unwrap_or("No description");
    let body = Rect {
        x: rect.x + 1,
        y: rect.y + 1,
        width: rect.width.saturating_sub(2),
        height: rect.height.saturating_sub(3),
    };
    frame.render_widget(
        Paragraph::new(description)
            .style(card_style.fg(Color::Gray))
            .wrap(Wrap { trim: true }),
        body,
    );

    let identity = ticket.assigned.as_deref().unwrap_or(&ticket.created_by);
    let owner = board.author_names.get(identity).map_or_else(
        || display_identity(identity).into(),
        |name| std::borrow::Cow::Borrowed(name.as_str()),
    );
    let priority = ticket
        .priority
        .map(|value| format!(" · P{value}"))
        .unwrap_or_default();
    let footer = Rect {
        x: rect.x + 1,
        y: rect.bottom().saturating_sub(2),
        width: rect.width.saturating_sub(2),
        height: 1,
    };
    frame.render_widget(
        Paragraph::new(format!("{} · {}{}", owner, ticket.state, priority))
            .style(card_style.fg(color)),
        footer,
    );
}

fn display_identity(identity: &str) -> String {
    identity
        .split_once('@')
        .map_or(identity, |(local, _)| local)
        .replace(['.', '_', '-'], " ")
        .split_whitespace()
        .map(|part| {
            let mut chars = part.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn column_color(column: Column) -> Color {
    match column {
        Column::Todo => Color::Yellow,
        Column::InProgress => Color::Cyan,
        Column::Done => Color::Green,
    }
}
