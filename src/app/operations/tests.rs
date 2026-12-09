use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::Instant;

use crate::{
    app::{
        App, Effect, Message, RenderMetrics, View,
        chrome::Confirm,
        operations::{
            ConfirmAction, Confirmation, OperationPhase, OperationState,
            update::OPERATION_OUTPUT_LIMIT,
        },
        overlay::Foreground,
        review::{ReviewPath, Target},
        status::Focus,
        tests::{completed, input, key, modified, press, send, status_reply, unopened_settings},
        update::{EditTarget, ExternalReply},
    },
    repository::{
        Command, CommitKind, Completion, EditAction, FileEdit, Mutation, MutationOutcome,
        OperationKind, RemoteOperation,
    },
};

#[test]
fn operation_output_is_sanitized_and_bounded() {
    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    app.operations.current = Some(OperationState {
        phase: OperationPhase::Running(OperationKind::Fetch),
        started: Instant::now(),
        output: Vec::new(),
        ansi_escape: false,
    });
    let output = |app: &App| {
        app.operations
            .current
            .as_ref()
            .expect("operation")
            .output
            .clone()
    };

    send(
        &mut app,
        completed(Completion::OperationOutput(
            b"plain\x1b[31mred\x1b[0m\0\n".to_vec(),
        )),
    );
    assert_eq!(output(&app), b"plainred\n");

    send(
        &mut app,
        completed(Completion::OperationOutput(vec![
            b'x';
            OPERATION_OUTPUT_LIMIT + 64
        ])),
    );
    assert_eq!(output(&app).len(), OPERATION_OUTPUT_LIMIT);
}

#[test]
fn fetch_waits_for_operations_but_not_for_a_refresh() {
    let now = Instant::now();
    let mut app = App::new(unopened_settings(), View::Status, now);
    send(&mut app, Message::Start);
    assert!(app.refresh.status_in_flight);
    let fetch = || input(key(KeyCode::Char('f')));
    let full = app.update(fetch(), now, 0, RenderMetrics::default());
    assert!(full.effects.is_empty());
    assert!(app.operations.current.is_none());

    assert!(matches!(
        send(&mut app, fetch()).as_slice(),
        [Effect::Repository(Command::Operate(RemoteOperation::Fetch))]
    ));
    assert!(send(&mut app, fetch()).is_empty());
    assert_eq!(
        app.chrome.message(),
        Some("Wait for the current operation before fetching")
    );
}

#[test]
fn quit_waits_for_an_accepted_write() {
    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    send(&mut app, Message::Start);
    send(
        &mut app,
        completed(status_reply(1, vec![modified("file.txt")], Vec::new())),
    );
    let staged = press(&mut app, KeyCode::Enter);
    let [
        Effect::Repository(Command::Mutate {
            receipt,
            mutation:
                Mutation::Edit(FileEdit {
                    action: EditAction::Stage,
                    ..
                }),
            ..
        }),
    ] = staged.as_slice()
    else {
        panic!("Enter stages the file");
    };
    press(&mut app, KeyCode::Char('q'));
    assert!(!app.quit);
    assert_eq!(
        app.chrome.message(),
        Some("Repository change still running; wait to quit")
    );

    send(
        &mut app,
        completed(Completion::Mutation {
            receipt: *receipt,
            result: Ok(MutationOutcome::Applied),
        }),
    );
    assert!(
        app.refresh.status_in_flight,
        "the refresh after it only reads"
    );
    press(&mut app, KeyCode::Char('q'));
    assert!(app.quit);
}

#[test]
fn a_tick_reloads_after_a_write_found_the_queue_full() {
    let now = Instant::now();
    let metrics = RenderMetrics::default();
    let mut app = app_after_first_status(View::History, now);
    app.show_confirmation(Confirmation {
        title: "Create branch",
        prompt: "Create topic?".into(),
        action: ConfirmAction::CreateBranch {
            name: "topic".into(),
            target: "abcdef12".into(),
        },
    });
    let accepted = app.update(input(key(KeyCode::Char('y'))), now, 1, metrics);
    let [Effect::Repository(Command::Mutate { receipt, .. })] = accepted.effects.as_slice() else {
        panic!("expected a branch write");
    };

    let written = completed(Completion::Mutation {
        receipt: *receipt,
        result: Ok(MutationOutcome::Applied),
    });
    assert!(app.update(written, now, 0, metrics).effects.is_empty());
    let retry = app.update(Message::Tick, now, 3, metrics);
    assert!(matches!(
        retry.effects.as_slice(),
        [
            Effect::Repository(Command::Refresh { .. }),
            Effect::Repository(Command::History { cursor: None, .. }),
            Effect::Repository(Command::Branches { .. }),
        ]
    ));
}

fn app_after_first_status(view: View, now: Instant) -> App {
    let mut app = App::new(unopened_settings(), view, now);
    let metrics = RenderMetrics::default();
    app.update(Message::Start, now, 3, metrics);
    app.update(
        completed(status_reply(1, Vec::new(), Vec::new())),
        now,
        3,
        metrics,
    );
    app
}

/// An app whose first Status refresh answered with one staged file and a dirty review draft.
fn app_with_review_draft() -> App {
    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    send(&mut app, Message::Start);
    send(
        &mut app,
        completed(status_reply(1, Vec::new(), vec![modified("file.txt")])),
    );
    app.review
        .add(
            "keep".into(),
            Target::File {
                path: ReviewPath::Status("file.txt".into()),
            },
        )
        .unwrap();
    assert!(app.review.dirty());
    app
}

fn request_reword(app: &mut App, id: &str) -> u64 {
    let preparing = send(
        app,
        Message::External(ExternalReply::Edited {
            target: EditTarget::Commit {
                id: id.into(),
                previous_message: "old".into(),
            },
            result: Ok("new".into()),
        }),
    );
    let [Effect::Repository(Command::PrepareReword { revision, .. })] = preparing.as_slice() else {
        panic!("expected a reword preview request");
    };
    *revision
}

fn reword_preview(revision: u64) -> Message {
    completed(Completion::RewordPrepared {
        revision,
        result: Ok("Rewrite one commit?".into()),
    })
}

#[test]
fn a_late_reword_preview_waits_behind_an_open_prompt() {
    for opener in ['p', 'q'] {
        let mut app = app_with_review_draft();
        let old = request_reword(&mut app, "abc");
        let latest = request_reword(&mut app, "def");
        press(&mut app, KeyCode::Char(opener));
        let opened = confirmation(&app).expect("a confirmation opens");
        send(&mut app, reword_preview(old));
        send(&mut app, reword_preview(latest));
        assert_eq!(confirmation(&app), Some(opened));
        press(&mut app, KeyCode::Char('n'));
        assert!(!app.modal_open());

        send(&mut app, Message::Tick);
        assert_eq!(confirmation(&app), Some("Rewrite history"));
        assert!(matches!(
            press(&mut app, KeyCode::Char('y')).as_slice(),
            [Effect::Repository(Command::ApplyReword { preview, .. })] if *preview == latest
        ));
    }
}

fn confirmation(app: &App) -> Option<&'static str> {
    match &app.foreground {
        Foreground::Confirm(Confirm::Repository(confirmation)) => Some(confirmation.title),
        Foreground::Confirm(Confirm::Quit) => Some("Quit"),
        _ => None,
    }
}

#[test]
fn quitting_may_abandon_commit_preparation_but_not_the_commit() {
    let mut app = app_with_review_draft();
    app.status.focus = Focus::Staged;
    let preparing = press(&mut app, KeyCode::Char('c'));
    assert!(matches!(
        preparing.as_slice(),
        [Effect::Repository(Command::PrepareCommit { amend: false })]
    ));

    // It only reads, so quit asks about the draft instead of waiting.
    press(&mut app, KeyCode::Char('q'));
    assert!(matches!(app.foreground, Foreground::Confirm(Confirm::Quit)));
    press(&mut app, KeyCode::Esc);
    assert!(!matches!(
        app.foreground,
        Foreground::Confirm(Confirm::Quit)
    ));

    send(
        &mut app,
        completed(Completion::PreparedCommit {
            kind: CommitKind::Normal,
            message: String::new(),
        }),
    );
    assert!(!app.operations.running());
    assert!(app.operations.commit_draft.exists());
    press(&mut app, KeyCode::Char('x'));
    let submitted = send(
        &mut app,
        input(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)),
    );
    assert!(matches!(
        submitted.as_slice(),
        [Effect::Repository(Command::Commit { .. })]
    ));

    // The submitted commit writes; hide the editor and quit must wait for it.
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('q'));
    assert!(!app.quit);
    assert!(!matches!(
        app.foreground,
        Foreground::Confirm(Confirm::Quit)
    ));
    assert_eq!(
        app.chrome.message(),
        Some("Operation still running · O show output")
    );
}
