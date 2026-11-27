use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

use crate::{
    app::{Screen, State},
    board::{self, BoardHitMap},
    ticket,
};

const FOOTER: &str = "jk navigate  H/L move  b board/backlog  Enter detail  a add  e edit  c comment  x archive  / filter  ? help";
const HELP: &str = "hjkl / arrows  navigate\nH / L  move ticket; Todo H sends to Backlog\nb  toggle Board / Backlog\nL in Backlog  promote to Todo\nEnter  details\nd  archive immediately in Todo; details elsewhere\na  create ticket in Backlog\ne  edit ticket\nc  comment\nx  archive as invalid\n/  filter\nr  refresh\nq  quit\n\nEsc to close";

pub(crate) fn draw(state: &State, frame: &mut Frame) -> BoardHitMap {
    let [heading, body, footer] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(3),
        Constraint::Length(2),
    ])
    .areas(frame.area());
    let mut title = state.cwd.display().to_string();
    if !state.board.filter.is_empty() {
        title.push_str("  /");
        title.push_str(&state.board.filter);
    }
    frame.render_widget(
        Paragraph::new(title).style(Style::default().add_modifier(Modifier::BOLD)),
        heading,
    );
    let hit_map = board::draw(&state.board, frame, body);
    let (message, color) = match &state.error {
        Some(error) => (error.format_current_context().to_string(), Color::Red),
        None => (FOOTER.to_owned(), Color::DarkGray),
    };
    frame.render_widget(
        Paragraph::new(message).style(Style::default().fg(color)),
        footer,
    );

    match &state.screen {
        Screen::Board => {}
        Screen::Help => popup(frame, "Help", HELP),
        Screen::Filter(input) => prompt(frame, "Filter", input),
        Screen::Ticket(screen) => ticket::draw(screen, &state.board, frame),
    }
    hit_map
}

pub(crate) fn prompt(frame: &mut Frame, title: &str, input: &str) {
    popup(frame, title, &format!("{input}\n\nEnter apply  Esc cancel"));
}

pub(crate) fn popup(frame: &mut Frame, title: &str, body: &str) {
    let area = centered(frame.area(), 80, 75);
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(body.trim_end_matches('\n'))
            .wrap(Wrap { trim: false })
            .block(Block::default().borders(Borders::ALL).title(title)),
        area,
    );
}

pub(crate) fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let [_, middle, _] = Layout::vertical([
        Constraint::Percentage((100 - height) / 2),
        Constraint::Percentage(height),
        Constraint::Percentage((100 - height) / 2),
    ])
    .areas(area);
    let [_, center, _] = Layout::horizontal([
        Constraint::Percentage((100 - width) / 2),
        Constraint::Percentage(width),
        Constraint::Percentage((100 - width) / 2),
    ])
    .areas(middle);
    center
}
