use ticgit_lib::Ticket;
use uuid::Uuid;

use crate::app::{Change, Effect, Screen};
use crate::store::Job;

use super::{Board, Column, Lane};

#[derive(Clone, Copy)]
pub(crate) enum Direction {
    Previous,
    Next,
}

#[derive(Clone, Copy)]
pub(crate) enum Message {
    Row(Direction),
    Column(Direction),
    MoveTicket(Direction),
    Select(Uuid),
    ToggleBacklog,
    OpenFilter,
    ApplyFilter,
    OpenHelp,
    Refresh,
}

pub(crate) fn update(board: &mut Board, screen: &mut Screen, message: Message) -> Change {
    match message {
        Message::Row(direction) => {
            let last = board.visible(board.lane()).count().saturating_sub(1);
            let row = step(board.row, direction, last);
            if row == board.row {
                return Change::Unchanged;
            }
            board.row = row;
            reconcile_selection(board, None);
        }
        Message::Column(direction) => {
            let Lane::Column(column) = board.lane() else {
                return Change::Unchanged;
            };
            board.column = adjacent(column, direction);
            board.row = 0;
            reconcile_selection(board, None);
        }
        Message::MoveTicket(direction) => {
            let Some(id) = board.selected else {
                return Change::Unchanged;
            };
            let lane = match (board.lane(), direction) {
                (Lane::Backlog, Direction::Previous) => return Change::Unchanged,
                (Lane::Backlog, Direction::Next) => Lane::Column(Column::Todo),
                (Lane::Column(Column::Todo), Direction::Previous) => Lane::Backlog,
                (Lane::Column(column), _) => Lane::Column(adjacent(column, direction)),
            };
            if lane == board.lane() {
                return Change::Unchanged;
            }
            return Change::Perform(Effect::Store(Job::Move { id, lane }));
        }
        Message::Select(id) => {
            let Some(lane) = board
                .ticket(id)
                .and_then(|ticket| Lane::for_state(ticket.state))
            else {
                return Change::Unchanged;
            };
            select(board, lane, id);
        }
        Message::ToggleBacklog => {
            board.backlog = !board.backlog;
            board.row = 0;
            reconcile_selection(board, None);
        }
        Message::OpenFilter => *screen = Screen::Filter(board.filter.clone()),
        Message::ApplyFilter => {
            let Screen::Filter(input) = screen else {
                return Change::Unchanged;
            };
            input.trim().clone_into(&mut board.filter);
            board.column = Column::Todo;
            board.row = 0;
            reconcile_selection(board, None);
            *screen = Screen::Board;
        }
        Message::OpenHelp => *screen = Screen::Help,
        Message::Refresh => return Change::Perform(Effect::Store(Job::List)),
    }
    Change::Redraw
}

pub(crate) fn replace_tickets(board: &mut Board, mut tickets: Vec<Ticket>) {
    tickets.sort_by_key(|ticket| {
        let column = match Lane::for_state(ticket.state) {
            Some(Lane::Column(column)) => Some(column),
            _ => None,
        };
        (column, ticket.priority, ticket.created_at)
    });
    board.tickets = tickets;
    reconcile_selection(board, board.selected);
}

pub(crate) fn select(board: &mut Board, lane: Lane, id: Uuid) {
    if let Lane::Column(column) = lane {
        board.column = column;
    }
    board.backlog = lane == Lane::Backlog;
    board.row = 0;
    reconcile_selection(board, Some(id));
}

fn reconcile_selection(board: &mut Board, preferred: Option<Uuid>) {
    let ids: Vec<_> = board
        .visible(board.lane())
        .map(|ticket| ticket.id)
        .collect();
    board.row = preferred
        .and_then(|id| ids.iter().position(|&visible| visible == id))
        .unwrap_or_else(|| board.row.min(ids.len().saturating_sub(1)));
    board.selected = ids.get(board.row).copied();
}

fn step(index: usize, direction: Direction, last: usize) -> usize {
    match direction {
        Direction::Previous => index.saturating_sub(1),
        Direction::Next => index.saturating_add(1).min(last),
    }
}

fn adjacent(column: Column, direction: Direction) -> Column {
    Column::ALL[step(column as usize, direction, Column::ALL.len() - 1)]
}
