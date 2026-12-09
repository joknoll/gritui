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
        Command, Completion, OperationKind, RemoteOperation, RepositoryError, RepositoryResult,
        Ticket, TicketChange, TicketSnapshot, TicketState, TicketWrite, TicketWritten, Users,
        WriteReceipt,
    },
};

const PLAN: &str = "34c62a60-e199-4033-bc42-af68e8ef6923";
const BUILD: &str = "5b0f4d1e-2a6c-4f7e-9d3b-8c1a2e4f6b70";
const SHIP: &str = "7d2e9f40-1b3c-4a5d-8e6f-0a9b8c7d6e5f";

#[test]
fn l_promotes_a_backlog_ticket_and_the_board_follows_it_to_todo() {
    let mut app = board(local(vec![
        ticket(PLAN, TicketState::New),
        ticket(BUILD, TicketState::Assigned),
    ]));
    press(&mut app, Char('b'));
    assert_eq!(app.tickets.lane(), Lane::Backlog);

    let (receipt, write) = sent(send(&mut app, input(shifted('L'))));
    let promote = change(PLAN, TicketChange::Lifecycle(TicketState::Assigned));
    assert_eq!(write, promote);
    // Worker runs changes in order; next one starts from board as shown.
    let (second, again) = sent(send(&mut app, input(shifted('L'))));
    assert_eq!(again, promote);

    let promoted = || {
        Ok(local(vec![
            ticket(PLAN, TicketState::Assigned),
            ticket(BUILD, TicketState::Assigned),
        ]))
    };
    send(&mut app, written(receipt, PLAN, promoted()));
    send(&mut app, written(second, PLAN, promoted()));
    assert_eq!(app.tickets.lane(), Lane::Column(Column::Todo));
    assert_eq!(selected(&app), Some(PLAN));
}

#[test]
fn init_asks_first_then_runs_ti_init_and_shows_the_local_board() {
    let mut app = board(TicketSnapshot::Uninitialized);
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
                snapshot: local(Vec::new()),
            }),
        }),
    );
    assert!(matches!(app.tickets.load, Load::Ready));
    assert!(app.tickets.writable());
    assert_eq!(app.chrome.message(), Some("TicGit initialized"));
}

#[test]
fn init_is_offered_over_a_snapshot_with_a_warning_and_not_once_local() {
    let tickets = || vec![ticket(PLAN, TicketState::Assigned)];
    let mut app = board(snapshot(false, tickets(), Users::default()));
    send(&mut app, input(shifted('I')));
    let prompt = init_prompt(&app).expect("a read-only board offers init");
    assert!(
        prompt.contains("starts empty") && prompt.contains("refs/meta/main"),
        "{prompt}"
    );
    press(&mut app, Char('n'));
    assert!(matches!(app.foreground, Foreground::None));

    let mut app = board(local(tickets()));
    assert!(send(&mut app, input(shifted('I'))).is_empty());
    assert!(init_prompt(&app).is_none(), "the local store exists");
}

#[test]
fn shift_s_syncs_after_confirmation_and_reloads_the_board() {
    let mut app = board(local(vec![ticket(PLAN, TicketState::Assigned)]));
    assert!(
        send(&mut app, input(shifted('S'))).is_empty(),
        "nothing runs yet"
    );
    assert!(matches!(
        &app.foreground,
        Foreground::Confirm(Confirm::Repository(Confirmation {
            action: ConfirmAction::ApproveOperation(RemoteOperation::TicketSync),
            prompt,
            ..
        })) if prompt.contains("ti sync") && prompt.contains("empty start commit")
    ));
    assert!(matches!(
        press(&mut app, Char('y')).as_slice(),
        [Effect::Repository(Command::Operate(
            RemoteOperation::TicketSync
        ))]
    ));

    let finished = send(
        &mut app,
        completed(Completion::OperationFinished {
            kind: OperationKind::TicketSync,
            result: Ok(()),
        }),
    );
    assert!(
        finished
            .iter()
            .any(|effect| matches!(effect, Effect::Repository(Command::Tickets))),
        "the board reloads"
    );
}

#[test]
fn f_fetches_and_p_pushes_after_confirmation_like_status() {
    let mut app = board(TicketSnapshot::Uninitialized);
    assert!(matches!(
        press(&mut app, Char('f')).as_slice(),
        [Effect::Repository(Command::Operate(RemoteOperation::Fetch))]
    ));

    let mut app = board(TicketSnapshot::Uninitialized);
    assert!(press(&mut app, Char('p')).is_empty(), "nothing runs yet");
    assert!(matches!(
        app.foreground,
        Foreground::Confirm(Confirm::Repository(Confirmation {
            action: ConfirmAction::ApproveOperation(RemoteOperation::Push),
            ..
        }))
    ));
    assert!(matches!(
        press(&mut app, Char('y')).as_slice(),
        [Effect::Repository(Command::Operate(RemoteOperation::Push))]
    ));
}

#[test]
fn the_picker_assigns_a_known_person_or_a_typed_email_and_rejects_unknown_users() {
    let users = Users::for_test(&[("ann", "ann@example.com")], Some("me@example.com"));
    let mut app = board(snapshot(
        true,
        vec![ticket(PLAN, TicketState::Assigned)],
        users,
    ));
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
    assert_eq!(
        sent(press(&mut app, Enter)).1,
        change(PLAN, TicketChange::Assign(Some("ann@example.com".into())))
    );

    let mut app = board(local(vec![ticket(PLAN, TicketState::Assigned)]));
    press(&mut app, Char('a'));
    send(&mut app, paste("zoe@example.com"));
    assert_eq!(
        sent(press(&mut app, Enter)).1,
        change(PLAN, TicketChange::Assign(Some("zoe@example.com".into())))
    );
}

#[test]
fn the_picker_offers_unassigned_first_and_ignores_the_current_value() {
    let mut assigned = ticket(PLAN, TicketState::Assigned);
    assigned.assigned = Some("ann@example.com".into());
    let users = Users::for_test(&[("ann", "ann@example.com")], None);
    let mut app = board(snapshot(true, vec![assigned], users));

    press(&mut app, Char('a'));
    send(&mut app, paste("ann"));
    assert!(press(&mut app, Enter).is_empty(), "already assigned");
    assert!(matches!(app.foreground, Foreground::None));

    press(&mut app, Char('a'));
    assert_eq!(
        sent(press(&mut app, Enter)).1,
        change(PLAN, TicketChange::Assign(None))
    );
}

#[test]
fn milestones_come_from_the_board_or_are_typed() {
    let mut shipped = ticket(BUILD, TicketState::Assigned);
    shipped.milestone = Some("v1".into());
    let mut app = board(local(vec![ticket(PLAN, TicketState::Assigned), shipped]));
    press(&mut app, Char('m'));
    assert_eq!(
        sent(press(&mut app, Enter)).1,
        change(PLAN, TicketChange::Milestone(Some("v1".into())))
    );

    let mut app = board(local(vec![ticket(PLAN, TicketState::Assigned)]));
    press(&mut app, Char('m'));
    send(&mut app, paste("v2"));
    assert_eq!(
        sent(press(&mut app, Enter)).1,
        change(PLAN, TicketChange::Milestone(Some("v2".into())))
    );
}

#[test]
fn priority_takes_a_whole_number_or_nothing_to_clear_it() {
    let mut prioritized = ticket(PLAN, TicketState::Assigned);
    prioritized.priority = Some(3);
    let mut app = board(local(vec![prioritized]));
    send(&mut app, input(shifted('P')));
    assert_eq!(prompt_text(&app), Some("3"));
    assert!(press(&mut app, Enter).is_empty(), "unchanged");
    assert_eq!(prompt_text(&app), None);

    send(&mut app, input(shifted('P')));
    send(&mut app, clear_line());
    send(&mut app, paste("high"));
    assert!(press(&mut app, Enter).is_empty());
    assert_eq!(
        app.chrome.message(),
        Some("Priority must be a whole number")
    );
    assert_eq!(prompt_text(&app), Some("high"));

    send(&mut app, clear_line());
    assert_eq!(
        sent(press(&mut app, Enter)).1,
        change(PLAN, TicketChange::Priority(None))
    );
}

#[test]
fn tags_send_what_was_added_and_removed() {
    let mut tagged = ticket(PLAN, TicketState::Assigned);
    tagged.tags = vec!["bug".into(), "ui".into()];
    let mut app = board(local(vec![tagged]));
    press(&mut app, Char('t'));
    assert_eq!(prompt_text(&app), Some("bug ui"));
    assert!(send(&mut app, paste(" ")).is_empty());
    assert!(press(&mut app, Enter).is_empty(), "unchanged");

    press(&mut app, Char('t'));
    send(&mut app, clear_line());
    send(&mut app, paste("ui, perf ui"));
    assert_eq!(
        sent(press(&mut app, Enter)).1,
        change(
            PLAN,
            TicketChange::Tags {
                add: vec!["perf".into()],
                remove: vec!["bug".into()],
            }
        )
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
    let mut app = board(local(vec![ticket(PLAN, TicketState::Assigned)]));
    assert!(loads(&send(&mut app, store_changed())));
    assert!(
        matches!(app.tickets.load, Load::Ready),
        "the board stays on screen while it reloads"
    );
    assert!(
        send(&mut app, store_changed()).is_empty(),
        "one load at a time"
    );

    let moved = || local(vec![ticket(PLAN, TicketState::InProgress)]);
    assert!(
        loads(&send(&mut app, loaded(moved()))),
        "a change during the load reloads once more"
    );
    assert_eq!(selected(&app), Some(PLAN));
    assert_eq!(app.tickets.lane(), Lane::Column(Column::InProgress));
    assert!(send(&mut app, loaded(moved())).is_empty());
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
    let mut app = board(local(vec![
        ticket(BUILD, TicketState::Assigned),
        ticket(SHIP, TicketState::Assigned),
    ]));
    press(&mut app, Char('j'));
    assert_eq!(selected(&app), Some(SHIP));

    let (receipt, write) = sent(send(&mut app, input(shifted('H'))));
    assert_eq!(
        write,
        change(SHIP, TicketChange::Lifecycle(TicketState::New))
    );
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
    assert!(app.tickets.pending.is_empty());
}

#[test]
fn moves_use_the_lane_state_and_stop_at_the_board_edges() {
    let mut app = board(local(vec![
        ticket(BUILD, TicketState::Blocked),
        ticket(SHIP, TicketState::Duplicate),
    ]));
    press(&mut app, Char('l'));
    assert_eq!(app.tickets.lane(), Lane::Column(Column::InProgress));
    let (receipt, write) = sent(send(&mut app, input(shifted('L'))));
    assert_eq!(
        write,
        change(BUILD, TicketChange::Lifecycle(TicketState::Resolved))
    );
    send(
        &mut app,
        written(
            receipt,
            BUILD,
            Ok(local(vec![
                ticket(BUILD, TicketState::Resolved),
                ticket(SHIP, TicketState::Duplicate),
            ])),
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
    let mut app = board(snapshot(
        false,
        vec![ticket(PLAN, TicketState::New)],
        Users::default(),
    ));
    press(&mut app, Char('b'));
    for action in [
        shifted('L'),
        shifted('A'),
        key(Char('s')),
        key(Char('c')),
        key(Char('e')),
        shifted('S'),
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
fn shift_a_assigns_the_ticket_to_me_without_moving_it() {
    let reviewed = || local(vec![ticket(BUILD, TicketState::Review)]);
    let mut app = board(reviewed());
    press(&mut app, Char('l'));

    let (receipt, write) = sent(send(&mut app, input(shifted('A'))));
    assert_eq!(write, change(BUILD, TicketChange::AssignToMe));
    send(&mut app, written(receipt, BUILD, Ok(reviewed())));
    assert_eq!(app.chrome.message(), Some("Assigned to you"));
    assert_eq!(app.tickets.lane(), Lane::Column(Column::InProgress));
}

#[test]
fn the_lifecycle_picker_starts_at_the_current_state() {
    let mut app = board(local(vec![ticket(BUILD, TicketState::Review)]));
    press(&mut app, Char('l'));

    press(&mut app, Char('s'));
    let Foreground::Menu(Menu {
        purpose: MenuPurpose::TicketState { .. },
        selected,
    }) = app.foreground
    else {
        panic!("s opens the lifecycle picker");
    };
    assert_eq!(selected, 4);
    assert!(
        press(&mut app, Char('5')).is_empty(),
        "choosing the current state changes nothing"
    );
    press(&mut app, Char('s'));
    assert_eq!(
        sent(press(&mut app, Char('4'))).1,
        change(BUILD, TicketChange::Lifecycle(TicketState::Blocked))
    );
}

#[test]
fn comments_are_sent_as_typed_and_keep_the_details_open() {
    let mut app = board(local(vec![ticket(BUILD, TicketState::Assigned)]));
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
    let (receipt, write) = sent(press(&mut app, Enter));
    assert_eq!(
        write,
        change(BUILD, TicketChange::Comment("-x works".into()))
    );
    assert!(!app.modal_open());
    send(
        &mut app,
        written(
            receipt,
            BUILD,
            Ok(local(vec![ticket(BUILD, TicketState::Assigned)])),
        ),
    );
    assert!(
        app.tickets.detail_scroll.is_some(),
        "details stay on the ticket"
    );
    assert_eq!(app.chrome.message(), Some("Comment added"));
}

#[test]
fn the_editor_saves_the_first_line_as_title_and_the_rest_as_description() {
    let mut app = board(local(vec![ticket(BUILD, TicketState::Assigned)]));
    app.settings.editor = Some("true".into());
    let effects = press(&mut app, Char('e'));
    let [Effect::EditText { text, .. }] = effects.as_slice() else {
        panic!("e opens the external editor");
    };
    assert_eq!(text, &format!("{BUILD} title\n"));
    let edited = |edit: &str| {
        Message::External(ExternalReply::Edited {
            target: EditTarget::Ticket {
                id: BUILD.to_owned(),
                previous: text.clone(),
            },
            result: Ok(edit.to_owned()),
        })
    };
    assert!(
        send(&mut app, edited(text)).is_empty(),
        "unchanged text is not saved"
    );
    assert!(send(&mut app, edited("\n\nBody\n")).is_empty());
    assert_eq!(app.chrome.message(), Some("Ticket title cannot be empty"));
    assert_eq!(
        sent(send(
            &mut app,
            edited("New title\r\n\r\nFirst\r\nSecond\r\n")
        ))
        .1,
        change(
            BUILD,
            TicketChange::Edit {
                title: "New title".into(),
                description: "First\nSecond".into(),
            }
        )
    );
}

#[test]
fn n_creates_a_ticket_and_the_board_follows_it_into_backlog() {
    let mut app = board(local(vec![ticket(BUILD, TicketState::Assigned)]));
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

    // ti chose UUID; board follows it from Todo into Backlog, then opens editor.
    let effects = send(
        &mut app,
        written(
            receipt,
            PLAN,
            Ok(local(vec![
                ticket(BUILD, TicketState::Assigned),
                ticket(PLAN, TicketState::New),
            ])),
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

fn ticket(id: &str, state: TicketState) -> Ticket {
    Ticket {
        id: id.to_owned(),
        title: format!("{id} title"),
        state,
        ..Ticket::default()
    }
}

/// `tickets` from local store, which `ti` can change, or else from read-only snapshot.
fn snapshot(writable: bool, tickets: Vec<Ticket>, users: Users) -> TicketSnapshot {
    TicketSnapshot::Loaded {
        source: if writable {
            "git-meta.sqlite"
        } else {
            "refs/meta/main"
        }
        .to_owned(),
        writable,
        tickets,
        users,
    }
}

fn local(tickets: Vec<Ticket>) -> TicketSnapshot {
    snapshot(true, tickets, Users::default())
}

fn board(snapshot: TicketSnapshot) -> App {
    let mut app = App::new(unopened_settings(), View::Tickets, Instant::now());
    app.tickets.replace(snapshot);
    app
}

fn paste(text: &str) -> Message {
    Message::Input(Input::Paste(text.to_owned()))
}

/// Clears one-line field: `ctrl-u` deletes to start from cursor at end.
fn clear_line() -> Message {
    input(KeyEvent::new(Char('u'), KeyModifiers::CONTROL))
}

fn prompt_text(app: &App) -> Option<&str> {
    match &app.foreground {
        Foreground::Prompt(prompt) => Some(prompt.input.text()),
        _ => None,
    }
}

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

fn change(id: &str, change: TicketChange) -> TicketWrite {
    TicketWrite::Change {
        id: id.to_owned(),
        change,
    }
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

fn written(receipt: WriteReceipt, id: &str, result: RepositoryResult<TicketSnapshot>) -> Message {
    let result = result.map(|snapshot| TicketWritten {
        id: Some(id.to_owned()),
        snapshot,
    });
    completed(Completion::TicketWritten { receipt, result })
}

fn selected(app: &App) -> Option<&str> {
    app.tickets.selected().map(|ticket| ticket.id.as_str())
}
