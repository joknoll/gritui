use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};

use crate::{
    app::{Message, Screen, State},
    board::{self, BoardHitMap, Column, Direction, Lane},
    ticket::{self, CreateMode},
};

pub(crate) fn message(event: &Event, state: &State, hits: &BoardHitMap) -> Option<Message> {
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => key_message(*key, state),
        Event::Mouse(event)
            if event.kind == MouseEventKind::Down(MouseButton::Left)
                && matches!(state.screen, Screen::Board) =>
        {
            let id = hits.ticket_at((event.column, event.row).into())?;
            Some(Message::Board(board::Message::Select(id)))
        }
        _ => None,
    }
}

fn key_message(key: KeyEvent, state: &State) -> Option<Message> {
    let message = match &state.screen {
        Screen::Board => return board_key(key.code, state),
        Screen::Help | Screen::Ticket(ticket::Screen::Detail(_)) => match key.code {
            KeyCode::Esc | KeyCode::Char('q') => Message::Close,
            _ => return None,
        },
        Screen::Ticket(ticket::Screen::Archive(id)) => match key.code {
            KeyCode::Char('y') => Message::Ticket(ticket::Message::Archive(*id)),
            KeyCode::Char('n') | KeyCode::Esc => Message::Close,
            _ => return None,
        },
        Screen::Filter(_) => input_key(key, Message::Board(board::Message::ApplyFilter))?,
        Screen::Ticket(ticket::Screen::Comment { .. }) => {
            input_key(key, Message::Ticket(ticket::Message::SubmitComment))?
        }
        Screen::Ticket(ticket::Screen::New { .. }) => {
            if key.code == KeyCode::Char('e') && key.modifiers.contains(KeyModifiers::CONTROL) {
                Message::Ticket(ticket::Message::Create(CreateMode::CreateAndEdit))
            } else {
                input_key(
                    key,
                    Message::Ticket(ticket::Message::Create(CreateMode::Create)),
                )?
            }
        }
    };
    Some(message)
}

fn board_key(key: KeyCode, state: &State) -> Option<Message> {
    use board::Message as Board;
    use ticket::Message as Ticket;

    let selection = state.board.selected;
    let message = match key {
        KeyCode::Char('q') | KeyCode::Esc => Message::Quit,
        KeyCode::Down | KeyCode::Char('j') => Message::Board(Board::Row(Direction::Next)),
        KeyCode::Up | KeyCode::Char('k') => Message::Board(Board::Row(Direction::Previous)),
        KeyCode::Right | KeyCode::Char('l') => Message::Board(Board::Column(Direction::Next)),
        KeyCode::Left | KeyCode::Char('h') => Message::Board(Board::Column(Direction::Previous)),
        KeyCode::Char('L') => Message::Board(Board::MoveTicket(Direction::Next)),
        KeyCode::Char('H') => Message::Board(Board::MoveTicket(Direction::Previous)),
        KeyCode::Char('d') if state.board.lane() == Lane::Column(Column::Todo) => {
            Message::Ticket(Ticket::Archive(selection?))
        }
        KeyCode::Enter | KeyCode::Char('d') => Message::Ticket(Ticket::Detail(selection?)),
        KeyCode::Char('a') => Message::Ticket(Ticket::New),
        KeyCode::Char('e') => Message::Ticket(Ticket::Edit(selection?)),
        KeyCode::Char('c') => Message::Ticket(Ticket::Comment(selection?)),
        KeyCode::Char('x') => Message::Ticket(Ticket::ArchivePrompt(selection?)),
        KeyCode::Char('/') => Message::Board(Board::OpenFilter),
        KeyCode::Char('r') => Message::Board(Board::Refresh),
        KeyCode::Char('b') => Message::Board(Board::ToggleBacklog),
        KeyCode::Char('?') => Message::Board(Board::OpenHelp),
        _ => return None,
    };
    Some(message)
}

fn input_key(key: KeyEvent, submit: Message) -> Option<Message> {
    match key.code {
        KeyCode::Esc => Some(Message::Close),
        KeyCode::Enter => Some(submit),
        KeyCode::Backspace => Some(Message::Backspace),
        KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            Some(Message::Append(ch))
        }
        _ => None,
    }
}
