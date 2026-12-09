use std::time::Instant;

use crossterm::event::{
    KeyCode::{Char, Enter},
    KeyEvent, KeyModifiers,
};

use super::{Column, Lane, Load, TicketPrompt};
use crate::{
    app::{
        App, Effect, Input, Message, RepositoryMessage, View,
        chrome::Confirm,
        operations::{ConfirmAction, Confirmation},
        overlay::{Foreground, Menu, MenuPurpose, Prompt, PromptPurpose},
        tests::{completed, input, key, press, send, shifted, unopened_settings},
        update::{EditTarget, ExternalReply},
    },
    repository::{
        Command, Completion, RepositoryError, Ticket, TicketChange, TicketSnapshot, TicketState,
        TicketWrite, TicketWritten, Users, WriteReceipt,
    },
};

const PLAN: &str = "34c62a60-e199-4033-bc42-af68e8ef6923";
const BUILD: &str = "5b0f4d1e-2a6c-4f7e-9d3b-8c1a2e4f6b70";
const SHIP: &str = "7d2e9f40-1b3c-4a5d-8e6f-0a9b8c7d6e5f";

#[test]
fn l_promotes_a_backlog_ticket_and_the_board_follows_it_to_todo() {
    let mut app = board(
        true,
        &[(PLAN, TicketState::New), (BUILD, TicketState::Assigned)],
    );
    press(&mut app, Char('b'));
    assert_eq!(app.tickets.lane(), Lane::Backlog);

    let (receipt, write) = sent_write(send(&mut app, input(shifted('L'))));
    assert_eq!(
        write,
        Sent {
            id: PLAN.to_owned(),
            change: TicketChange::Lifecycle(TicketState::Assigned),
        }
    );
    // One change at a time: a second move would start from the stale lane.
    assert!(send(&mut app, input(shifted('L'))).is_empty());
    assert_eq!(
        app.chrome.message(),
        Some("Wait for the ticket change to finish")
    );
    press(&mut app, Char('q'));
    assert!(!app.quit, "quitting waits for the accepted write");

    send(
        &mut app,
        written(
            receipt,
            PLAN,
            Ok(snapshot(
                true,
                &[
                    (PLAN, TicketState::Assigned),
                    (BUILD, TicketState::Assigned),
                ],
            )),
        ),
    );
    assert_eq!(app.tickets.lane(), Lane::Column(Column::Todo));
    assert_eq!(selected(&app), Some(PLAN));
    assert!(app.tickets.pending.is_none());
    assert!(!app.operations.writing());
}

#[test]
fn init_asks_first_then_runs_ti_init_and_shows_the_local_board() {
    let mut app = App::new(unopened_settings(), View::Tickets, Instant::now());
    app.tickets.replace(TicketSnapshot::Uninitialized);
    assert!(
        send(&mut app, input(shifted('I'))).is_empty(),
        "nothing runs yet"
    );
    let prompt = init_prompt(&app).expect("init asks first");
    assert!(prompt.contains("blob:none"), "{prompt}");
    assert!(!prompt.contains("starts empty"), "{prompt}");

    let (receipt, write) = sent(press(&mut app, Char('y')));
    assert_eq!(write, TicketWrite::Init);
    assert_eq!(app.chrome.message(), Some("Running ti init…"));
    send(
        &mut app,
        completed(Completion::TicketWritten {
            receipt,
            result: Ok(TicketWritten {
                id: None,
                snapshot: snapshot(true, &[]),
            }),
        }),
    );
    assert!(matches!(app.tickets.load, Load::Ready));
    assert!(app.tickets.writable());
    assert_eq!(app.chrome.message(), Some("TicGit initialized"));
}

#[test]
fn init_is_offered_over_a_snapshot_with_a_warning_and_not_once_local() {
    let mut app = board(false, &[(PLAN, TicketState::Assigned)]);
    send(&mut app, input(shifted('I')));
    let prompt = init_prompt(&app).expect("a read-only board offers init");
    assert!(
        prompt.contains("starts empty") && prompt.contains("refs/meta/main"),
        "{prompt}"
    );
    press(&mut app, Char('n'));
    assert!(matches!(app.foreground, Foreground::None));

    let mut app = board(true, &[(PLAN, TicketState::Assigned)]);
    assert!(send(&mut app, input(shifted('I'))).is_empty());
    assert!(init_prompt(&app).is_none(), "the local store exists");
}

#[test]
fn the_picker_assigns_a_known_person_or_a_typed_email_and_rejects_unknown_users() {
    let users = Users::for_test(&[("ann", "ann@example.com")], Some("me@example.com"));
    let mut app = board_with(vec![todo(PLAN)], users);
    assert!(press(&mut app, Char('a')).is_empty());
    assert!(matches!(app.foreground, Foreground::Picker(_)));

    send(&mut app, paste("zed"));
    assert!(press(&mut app, Enter).is_empty());
    assert_eq!(
        app.chrome.message(),
        Some("Unknown user; type an email or a ti users nick")
    );
    assert!(
        matches!(app.foreground, Foreground::Picker(_)),
        "stays open"
    );

    send(&mut app, clear_line());
    send(&mut app, paste("ann"));
    let (_, write) = sent_write(press(&mut app, Enter));
    assert_eq!(
        write.change,
        TicketChange::Assign(Some("ann@example.com".into()))
    );

    let mut app = board_with(vec![todo(PLAN)], Users::default());
    press(&mut app, Char('a'));
    send(&mut app, paste("zoe@example.com"));
    let (_, write) = sent_write(press(&mut app, Enter));
    assert_eq!(
        write.change,
        TicketChange::Assign(Some("zoe@example.com".into()))
    );
}

#[test]
fn the_picker_offers_unassigned_first_and_ignores_the_current_value() {
    let mut ticket = todo(PLAN);
    ticket.assigned = Some("ann@example.com".into());
    let users = Users::for_test(&[("ann", "ann@example.com")], None);
    let mut app = board_with(vec![ticket], users);

    press(&mut app, Char('a'));
    send(&mut app, paste("ann"));
    assert!(press(&mut app, Enter).is_empty(), "already assigned");
    assert!(matches!(app.foreground, Foreground::None));

    press(&mut app, Char('a'));
    let (_, write) = sent_write(press(&mut app, Enter));
    assert_eq!(write.change, TicketChange::Assign(None));
}

#[test]
fn milestones_come_from_the_board_or_are_typed() {
    let mut shipped = todo(BUILD);
    shipped.milestone = Some("v1".into());
    let mut app = board_with(vec![todo(PLAN), shipped], Users::default());
    press(&mut app, Char('m'));
    let (_, write) = sent_write(press(&mut app, Enter));
    assert_eq!(write.change, TicketChange::Milestone(Some("v1".into())));

    let mut app = board_with(vec![todo(PLAN)], Users::default());
    press(&mut app, Char('m'));
    send(&mut app, paste("v2"));
    let (_, write) = sent_write(press(&mut app, Enter));
    assert_eq!(write.change, TicketChange::Milestone(Some("v2".into())));
}

#[test]
fn priority_takes_a_whole_number_or_nothing_to_clear_it() {
    let mut ticket = todo(PLAN);
    ticket.priority = Some(3);
    let mut app = board_with(vec![ticket], Users::default());
    press(&mut app, Char('p'));
    assert_eq!(prompt_text(&app), Some("3"));
    assert!(press(&mut app, Enter).is_empty(), "unchanged");
    assert_eq!(prompt_text(&app), None);

    press(&mut app, Char('p'));
    send(&mut app, clear_line());
    send(&mut app, paste("high"));
    assert!(press(&mut app, Enter).is_empty());
    assert_eq!(
        app.chrome.message(),
        Some("Priority must be a whole number")
    );
    assert_eq!(prompt_text(&app), Some("high"));

    send(&mut app, clear_line());
    let (_, write) = sent_write(press(&mut app, Enter));
    assert_eq!(write.change, TicketChange::Priority(None));
}

#[test]
fn tags_send_what_was_added_and_removed() {
    let mut ticket = todo(PLAN);
    ticket.tags = vec!["bug".into(), "ui".into()];
    let mut app = board_with(vec![ticket], Users::default());
    press(&mut app, Char('t'));
    assert_eq!(prompt_text(&app), Some("bug ui"));
    assert!(send(&mut app, paste(" ")).is_empty());
    assert!(press(&mut app, Enter).is_empty(), "unchanged");

    press(&mut app, Char('t'));
    send(&mut app, clear_line());
    send(&mut app, paste("ui, perf ui"));
    let (_, write) = sent_write(press(&mut app, Enter));
    assert_eq!(
        write.change,
        TicketChange::Tags {
            add: vec!["perf".into()],
            remove: vec!["bug".into()],
        }
    );
}

fn store_changed() -> Message {
    Message::Repository(RepositoryMessage::TicketsChanged)
}

fn loaded(snapshot: TicketSnapshot) -> Message {
    completed(Completion::Tickets(Ok(snapshot)))
}

fn loads(effects: &[Effect]) -> bool {
    matches!(effects, [Effect::Repository(Command::Tickets)])
}

#[test]
fn store_changes_reload_the_shown_board_in_place() {
    let mut app = board(true, &[(PLAN, TicketState::Assigned)]);
    assert!(loads(&send(&mut app, store_changed())));
    assert!(
        matches!(app.tickets.load, Load::Ready),
        "the board stays on screen while it reloads"
    );
    assert!(
        send(&mut app, store_changed()).is_empty(),
        "one load at a time"
    );

    let moved = snapshot(true, &[(PLAN, TicketState::InProgress)]);
    assert!(
        loads(&send(&mut app, loaded(moved.clone()))),
        "a change during the load reloads once more"
    );
    assert_eq!(selected(&app), Some(PLAN));
    assert_eq!(app.tickets.lane(), Lane::Column(Column::InProgress));
    assert!(send(&mut app, loaded(moved)).is_empty());
}

#[test]
fn store_changes_wait_until_the_board_is_shown() {
    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    assert!(send(&mut app, store_changed()).is_empty());
    assert!(
        loads(&press(&mut app, Char('4'))),
        "opening Tickets loads it"
    );
}

#[test]
fn a_failed_move_keeps_the_selection_and_shows_the_error() {
    let mut app = board(
        true,
        &[
            (BUILD, TicketState::Assigned),
            (SHIP, TicketState::Assigned),
        ],
    );
    press(&mut app, Char('j'));
    assert_eq!(selected(&app), Some(SHIP));

    let (receipt, write) = sent_write(send(&mut app, input(shifted('H'))));
    assert_eq!(write.id, SHIP);
    assert_eq!(write.change, TicketChange::Lifecycle(TicketState::New));
    send(
        &mut app,
        written(
            receipt,
            SHIP,
            Err(
                rootcause::Report::<RepositoryError>::new(RepositoryError::Operation("ti failed"))
                    .attach("database is locked".to_owned()),
            ),
        ),
    );
    assert_eq!(app.tickets.lane(), Lane::Column(Column::Todo));
    assert_eq!(selected(&app), Some(SHIP));
    assert_eq!(app.chrome.message(), Some("ti failed (database is locked)"));
    assert!(app.tickets.pending.is_none());
}

#[test]
fn moves_use_the_lane_state_and_stop_at_the_board_edges() {
    let mut app = board(
        true,
        &[
            (BUILD, TicketState::Blocked),
            (SHIP, TicketState::Duplicate),
        ],
    );
    press(&mut app, Char('l'));
    assert_eq!(app.tickets.lane(), Lane::Column(Column::InProgress));
    let (receipt, write) = sent_write(send(&mut app, input(shifted('L'))));
    assert_eq!(write.change, TicketChange::Lifecycle(TicketState::Resolved));
    send(
        &mut app,
        written(
            receipt,
            BUILD,
            Ok(snapshot(
                true,
                &[
                    (BUILD, TicketState::Resolved),
                    (SHIP, TicketState::Duplicate),
                ],
            )),
        ),
    );
    assert_eq!(app.tickets.lane(), Lane::Column(Column::Done));
    assert_eq!(selected(&app), Some(BUILD));
    assert!(
        send(&mut app, input(shifted('L'))).is_empty(),
        "Done is the last lane"
    );
    press(&mut app, Char('b'));
    assert!(
        send(&mut app, input(shifted('H'))).is_empty(),
        "Backlog has no lane before it"
    );
}

#[test]
fn serialized_snapshots_are_read_only() {
    let mut app = board(false, &[(PLAN, TicketState::New)]);
    press(&mut app, Char('b'));
    for action in [
        shifted('L'),
        shifted('A'),
        key(Char('s')),
        key(Char('c')),
        key(Char('e')),
    ] {
        assert!(send(&mut app, input(action)).is_empty());
        assert!(!app.modal_open());
        assert!(
            app.chrome
                .message()
                .is_some_and(|message| message.contains("read-only"))
        );
    }
}

#[test]
fn ticket_actions_send_explicit_changes_without_moving_the_card() {
    let mut app = board(true, &[(BUILD, TicketState::Review)]);
    app.settings.editor = Some("true".into());
    press(&mut app, Char('l'));

    let (receipt, write) = sent_write(send(&mut app, input(shifted('A'))));
    assert_eq!(write.change, TicketChange::AssignToMe);
    send(
        &mut app,
        written(
            receipt,
            BUILD,
            Ok(snapshot(true, &[(BUILD, TicketState::Review)])),
        ),
    );
    assert_eq!(app.chrome.message(), Some("Assigned to you"));
    assert_eq!(app.tickets.lane(), Lane::Column(Column::InProgress));

    press(&mut app, Char('s'));
    let Foreground::Menu(Menu {
        purpose: MenuPurpose::TicketState { .. },
        selected,
    }) = app.foreground
    else {
        panic!("s opens the lifecycle picker");
    };
    assert_eq!(selected, 4, "the current state is preselected");
    assert!(
        press(&mut app, Char('5')).is_empty(),
        "choosing the current state changes nothing"
    );
    press(&mut app, Char('s'));
    let (receipt, write) = sent_write(press(&mut app, Char('4')));
    assert_eq!(write.change, TicketChange::Lifecycle(TicketState::Blocked));
    send(
        &mut app,
        written(
            receipt,
            BUILD,
            Ok(snapshot(true, &[(BUILD, TicketState::Blocked)])),
        ),
    );

    press(&mut app, Enter);
    assert!(app.tickets.detail_scroll.is_some(), "Enter opens details");
    press(&mut app, Char('c'));
    press(&mut app, Char(' '));
    press(&mut app, Enter);
    assert!(
        matches!(
            &app.foreground,
            Foreground::Prompt(Prompt {
                purpose: PromptPurpose::Tickets(TicketPrompt::Comment { .. }),
                ..
            })
        ),
        "a blank comment stays open"
    );
    for character in "-x works".chars() {
        press(&mut app, Char(character));
    }
    let (receipt, write) = sent_write(press(&mut app, Enter));
    assert_eq!(write.change, TicketChange::Comment("-x works".into()));
    assert!(!app.modal_open());
    send(
        &mut app,
        written(
            receipt,
            BUILD,
            Ok(snapshot(true, &[(BUILD, TicketState::Blocked)])),
        ),
    );
    assert!(
        app.tickets.detail_scroll.is_some(),
        "details stay on the ticket"
    );
    assert_eq!(app.chrome.message(), Some("Comment added"));

    let effects = press(&mut app, Char('e'));
    let [Effect::EditText { text, target, .. }] = effects.as_slice() else {
        panic!("e opens the external editor");
    };
    assert_eq!(text, &format!("{BUILD} title\n"));
    let EditTarget::Ticket { id, previous } = target else {
        panic!("the editor edits the ticket");
    };
    let edited = |text: &str| {
        Message::External(ExternalReply::Edited {
            target: EditTarget::Ticket {
                id: id.clone(),
                previous: previous.clone(),
            },
            result: Ok(text.to_owned()),
        })
    };
    assert!(
        send(&mut app, edited(text)).is_empty(),
        "unchanged text is not saved"
    );
    assert!(send(&mut app, edited("\n\nBody\n")).is_empty());
    assert_eq!(app.chrome.message(), Some("Ticket title cannot be empty"));
    let (_, write) = sent_write(send(
        &mut app,
        edited("New title\r\n\r\nFirst\r\nSecond\r\n"),
    ));
    assert_eq!(
        write.change,
        TicketChange::Edit {
            title: "New title".into(),
            description: "First\nSecond".into(),
        }
    );
}

#[test]
fn n_creates_a_ticket_and_the_board_follows_it_into_backlog() {
    let mut app = board(true, &[(BUILD, TicketState::Assigned)]);
    app.settings.editor = Some("true".into());
    press(&mut app, Char('n'));
    assert!(matches!(
        &app.foreground,
        Foreground::Prompt(Prompt {
            purpose: PromptPurpose::Tickets(TicketPrompt::New),
            input,
        }) if input.text().is_empty()
    ));
    press(&mut app, Enter);
    assert_eq!(app.chrome.message(), Some("Ticket title cannot be empty"));
    for character in "Plan it".chars() {
        press(&mut app, Char(character));
    }
    let effects = send(
        &mut app,
        input(KeyEvent::new(Char('e'), KeyModifiers::CONTROL)),
    );
    let (receipt, write) = sent(effects);
    assert_eq!(
        write,
        TicketWrite::Create {
            title: "Plan it".into()
        }
    );
    assert!(!app.modal_open());

    // ti chose the UUID; the board follows it from Todo into Backlog, then opens the editor.
    let effects = send(
        &mut app,
        written(
            receipt,
            PLAN,
            Ok(snapshot(
                true,
                &[(BUILD, TicketState::Assigned), (PLAN, TicketState::New)],
            )),
        ),
    );
    assert_eq!(app.tickets.lane(), Lane::Backlog);
    assert_eq!(selected(&app), Some(PLAN));
    assert_eq!(app.chrome.message(), Some("Ticket created"));
    assert!(matches!(
        effects.as_slice(),
        [Effect::EditText {
            target: EditTarget::Ticket { id, .. },
            ..
        }] if id == PLAN
    ));
}

fn board(writable: bool, tickets: &[(&str, TicketState)]) -> App {
    let mut app = App::new(unopened_settings(), View::Tickets, Instant::now());
    app.tickets.replace(snapshot(writable, tickets));
    app
}

fn snapshot(writable: bool, tickets: &[(&str, TicketState)]) -> TicketSnapshot {
    TicketSnapshot::Loaded {
        source: if writable {
            "git-meta.sqlite"
        } else {
            "refs/meta/main"
        }
        .to_owned(),
        writable,
        tickets: tickets
            .iter()
            .map(|&(id, state)| Ticket {
                id: id.to_owned(),
                title: format!("{id} title"),
                description: None,
                state,
                assigned: None,
                priority: None,
                tags: Vec::new(),
                comments: Vec::new(),
                ..Ticket::default()
            })
            .collect(),
        users: Users::default(),
    }
}

/// An editable board of `tickets` whose people are `users`.
fn board_with(tickets: Vec<Ticket>, users: Users) -> App {
    let mut app = App::new(unopened_settings(), View::Tickets, Instant::now());
    app.tickets.replace(TicketSnapshot::Loaded {
        source: "git-meta.sqlite".to_owned(),
        writable: true,
        tickets,
        users,
    });
    app
}

fn todo(id: &str) -> Ticket {
    Ticket {
        id: id.to_owned(),
        title: format!("{id} title"),
        state: TicketState::Assigned,
        ..Ticket::default()
    }
}

fn paste(text: &str) -> Message {
    Message::Input(Input::Paste(text.to_owned()))
}

/// Clears a one-line field: `ctrl-u` deletes to the start from the cursor at the end.
fn clear_line() -> Message {
    input(KeyEvent::new(Char('u'), KeyModifiers::CONTROL))
}

/// The text of the open prompt, if one is open.
fn prompt_text(app: &App) -> Option<&str> {
    match &app.foreground {
        Foreground::Prompt(prompt) => Some(prompt.input.text()),
        _ => None,
    }
}

/// The question `I` asked, if it opened one.
fn init_prompt(app: &App) -> Option<&str> {
    match &app.foreground {
        Foreground::Confirm(Confirm::Repository(Confirmation {
            action: ConfirmAction::InitTickets,
            prompt,
            ..
        })) => Some(prompt),
        _ => None,
    }
}

/// A change the board sent for an existing ticket.
#[derive(Debug, PartialEq, Eq)]
struct Sent {
    id: String,
    change: TicketChange,
}

fn sent(effects: Vec<Effect>) -> (WriteReceipt, TicketWrite) {
    let mut effects = effects.into_iter();
    match (effects.next(), effects.next()) {
        (Some(Effect::Repository(Command::TicketWrite { receipt, write })), None) => {
            (receipt, write)
        }
        _ => panic!("expected exactly one ticket write"),
    }
}

fn sent_write(effects: Vec<Effect>) -> (WriteReceipt, Sent) {
    match sent(effects) {
        (receipt, TicketWrite::Change { id, change }) => (receipt, Sent { id, change }),
        (_, TicketWrite::Create { .. } | TicketWrite::Init) => {
            panic!("expected a change to a ticket")
        }
    }
}

fn written(
    receipt: WriteReceipt,
    id: &str,
    result: crate::repository::RepositoryResult<TicketSnapshot>,
) -> Message {
    let result = result.map(|snapshot| TicketWritten {
        id: Some(id.to_owned()),
        snapshot,
    });
    completed(Completion::TicketWritten { receipt, result })
}

fn selected(app: &App) -> Option<&str> {
    app.tickets.selected().map(|ticket| ticket.id.as_str())
}
