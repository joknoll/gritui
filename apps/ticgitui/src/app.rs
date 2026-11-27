use std::path::PathBuf;

use rootcause::Report;

use crate::{
    board::{self, AuthorNames, Board, Lane},
    store::{Followup, Job, Snapshot, TicketError},
    ticket,
};

pub(crate) enum Screen {
    Board,
    Filter(String),
    Help,
    Ticket(ticket::Screen),
}

pub(crate) struct State {
    pub(crate) cwd: PathBuf,
    pub(crate) board: Board,
    pub(crate) screen: Screen,
    pub(crate) error: Option<Report<TicketError>>,
}

impl State {
    pub(crate) fn new(cwd: PathBuf, authors: AuthorNames) -> Self {
        Self {
            cwd,
            board: Board::new(authors),
            screen: Screen::Board,
            error: None,
        }
    }
}

pub(crate) enum Message {
    Quit,
    Close,
    Append(char),
    Backspace,
    Board(board::Message),
    Ticket(ticket::Message),
    Completed(Result<Snapshot, Report<TicketError>>),
}

pub(crate) enum Effect {
    Quit,
    Store(Job),
}

pub(crate) enum Change {
    Unchanged,
    Redraw,
    Perform(Effect),
    RedrawAndPerform(Effect),
}

pub(crate) fn update(state: &mut State, message: Message) -> Change {
    match message {
        Message::Quit => Change::Perform(Effect::Quit),
        Message::Close => {
            state.screen = Screen::Board;
            Change::Redraw
        }
        Message::Append(ch) => {
            let Some(input) = focused_input(&mut state.screen) else {
                return Change::Unchanged;
            };
            input.push(ch);
            Change::Redraw
        }
        Message::Backspace => {
            let Some(input) = focused_input(&mut state.screen) else {
                return Change::Unchanged;
            };
            if input.pop().is_some() {
                Change::Redraw
            } else {
                Change::Unchanged
            }
        }
        Message::Board(message) => board::update(&mut state.board, &mut state.screen, message),
        Message::Ticket(message) => ticket::update(&state.board, &mut state.screen, message),
        Message::Completed(Ok(snapshot)) => apply_snapshot(state, snapshot),
        Message::Completed(Err(error)) => {
            state.error = Some(error);
            Change::Redraw
        }
    }
}

fn focused_input(screen: &mut Screen) -> Option<&mut String> {
    match screen {
        Screen::Filter(text)
        | Screen::Ticket(
            ticket::Screen::New { title: text } | ticket::Screen::Comment { body: text, .. },
        ) => Some(text),
        _ => None,
    }
}

fn apply_snapshot(state: &mut State, snapshot: Snapshot) -> Change {
    match snapshot.tickets {
        Ok(tickets) => {
            board::replace_tickets(&mut state.board, tickets);
            state.error = None;
        }
        Err(error) => state.error = Some(error),
    }
    match snapshot.followup {
        Followup::None => {}
        Followup::Close => state.screen = Screen::Board,
        Followup::Moved { id, lane } => board::select(&mut state.board, lane, id),
        Followup::Created { id, mode } => {
            board::select(&mut state.board, Lane::Backlog, id);
            state.screen = Screen::Board;
            if matches!(mode, ticket::CreateMode::CreateAndEdit)
                && let Change::Perform(effect) =
                    ticket::update(&state.board, &mut state.screen, ticket::Message::Edit(id))
            {
                return Change::RedrawAndPerform(effect);
            }
        }
    }
    Change::Redraw
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
