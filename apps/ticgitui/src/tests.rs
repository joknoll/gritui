use std::collections::{BTreeMap, BTreeSet};

use ratatui::{Terminal, backend::TestBackend};
use rootcause::Report;
use ticgit_lib::{Ticket, TicketState};
use uuid::Uuid;

use crate::{
    board::{self, Column, Direction, Lane},
    store::{Followup, Job, Snapshot, TicketError},
    ticket, view,
};

use super::{Change, Effect, Message, Screen, State, update};

#[test]
fn move_keeps_the_selection_until_the_worker_applies_the_change() {
    let mut state = new_state();
    let ticket = fixture(TicketState::Assigned);
    let id = ticket.id;
    let loaded = Snapshot {
        tickets: Ok(vec![ticket]),
        followup: Followup::None,
    };
    assert!(matches!(
        update(&mut state, Message::Completed(Ok(loaded))),
        Change::Redraw
    ));
    let movement = Message::Board(board::Message::MoveTicket(Direction::Next));
    assert!(
        matches!(update(&mut state, movement), Change::Perform(Effect::Store(Job::Move { id: requested, lane: Lane::Column(Column::InProgress) })) if requested == id)
    );
    assert_eq!(state.board.column, Column::Todo);

    let rejected = Message::Completed(Err(Report::new(TicketError::Operation("moving ticket"))));
    assert!(matches!(update(&mut state, rejected), Change::Redraw));
    assert_eq!(state.board.column, Column::Todo);
    assert!(state.error.is_some());

    let completed = Message::Completed(Ok(Snapshot {
        tickets: Ok(vec![fixture(TicketState::InProgress)]),
        followup: Followup::Moved {
            id,
            lane: Lane::Column(Column::InProgress),
        },
    }));
    assert!(matches!(update(&mut state, completed), Change::Redraw));
    assert_eq!(state.board.column, Column::InProgress);
    assert_eq!(state.board.selected, Some(id));
    assert!(state.error.is_none());
}

#[test]
fn failed_create_preserves_the_draft_for_resubmission() {
    let mut state = new_state();
    assert!(matches!(
        update(&mut state, Message::Ticket(ticket::Message::New)),
        Change::Redraw
    ));
    assert!(matches!(
        update(&mut state, Message::Append('a')),
        Change::Redraw
    ));
    let submission = Message::Ticket(ticket::Message::Create(ticket::CreateMode::Create));
    assert!(
        matches!(update(&mut state, submission), Change::Perform(Effect::Store(Job::Create { title, .. })) if title == "a")
    );
    let failure = Message::Completed(Err(Report::new(TicketError::Operation("creating ticket"))));
    assert!(matches!(update(&mut state, failure), Change::Redraw));
    assert!(matches!(state.screen, Screen::Ticket(ticket::Screen::New { title }) if title == "a"));
}

#[test]
fn refresh_keeps_the_selected_ticket_when_priorities_reorder() {
    let mut state = new_state();
    let selected = fixture(TicketState::Assigned);
    let id = selected.id;
    let mut other = fixture(TicketState::Assigned);
    other.id = Uuid::from_u128(2);
    other.priority = Some(1);
    board::replace_tickets(&mut state.board, vec![selected.clone(), other.clone()]);
    assert_eq!(state.board.selected, Some(id));

    let mut reprioritized = selected;
    reprioritized.priority = Some(2);
    board::replace_tickets(&mut state.board, vec![reprioritized, other]);

    assert_eq!(state.board.selected, Some(id));
    assert_eq!(state.board.row, 1);
}

#[test]
fn filtered_out_create_does_not_leave_a_hidden_selection() {
    let mut state = new_state();
    state.board.filter = "something else".into();
    let ticket = fixture(TicketState::New);
    let id = ticket.id;
    let created = Message::Completed(Ok(Snapshot {
        tickets: Ok(vec![ticket]),
        followup: Followup::Created {
            id,
            mode: ticket::CreateMode::Create,
        },
    }));
    update(&mut state, created);

    assert_eq!(state.board.selected, None);
    assert!(matches!(state.screen, Screen::Board));
}

#[test]
fn draw_backlog_lines_and_report_the_rendered_hit() {
    let mut state = new_state();
    let ticket = fixture(TicketState::New);
    let id = ticket.id;
    let loaded = Message::Completed(Ok(Snapshot {
        tickets: Ok(vec![ticket]),
        followup: Followup::None,
    }));
    update(&mut state, loaded);
    update(&mut state, Message::Board(board::Message::ToggleBacklog));
    let Ok(mut terminal) = Terminal::new(TestBackend::new(32, 8));
    let mut hits = board::BoardHitMap::default();
    let Ok(_) = terminal.draw(|frame| hits = view::draw(&state, frame));
    let buffer = terminal.backend().buffer();
    let lines: Vec<_> = buffer
        .content()
        .chunks(usize::from(buffer.area.width))
        .map(|row| {
            row.iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
        })
        .collect();
    let lines: Vec<_> = lines.iter().map(|line| line.trim_end()).collect();
    assert_eq!(
        lines,
        [
            "/fixture",
            "",
            " Backlog (1) ───────────────────",
            "      Example                  F",
            "",
            "",
            "jk navigate  H/L move  b board/b",
            "",
        ]
    );
    assert_eq!(hits.ticket_at((7, 3).into()), Some(id));
}

fn new_state() -> State {
    State::new("/fixture".into(), board::AuthorNames::new())
}

fn fixture(state: TicketState) -> Ticket {
    Ticket {
        id: Uuid::from_u128(1),
        title: "Example".into(),
        description: Some("Sample".into()),
        spec: None,
        status: state.status(),
        state,
        assigned: None,
        closed_by: None,
        priority: None,
        points: None,
        milestone: None,
        code: None,
        parent: None,
        children: BTreeSet::new(),
        depends_on: BTreeSet::new(),
        blocks: BTreeSet::new(),
        tags: BTreeSet::new(),
        meta: BTreeMap::new(),
        comments: Vec::new(),
        created_at: std::time::SystemTime::UNIX_EPOCH.into(),
        created_by: "fixture@example.invalid".into(),
    }
}
