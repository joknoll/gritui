use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::Instant;

use crate::{
    app::{
        App, Effect, Input, Message, RenderMetrics, RepositoryMessage, View,
        operations::{OperationState, update::OPERATION_OUTPUT_LIMIT},
        review::Target,
        status::Focus,
        tests::{TestApp, unopened_settings},
        update::{EditTarget, ExternalReply},
    },
    fixture::init_repo,
    repository::{
        Command, CommitKind, Completion, EditAction, FileEdit, Mutation, OperationKind,
        RevertStatus, RewordPreview, StatusItem, StatusItemType,
    },
};

#[test]
fn operation_output_is_sanitized_and_bounded() {
    let temp = tempfile::tempdir().expect("temporary repository");
    init_repo(temp.path());
    let mut app = TestApp::new(temp.path().to_path_buf(), View::Status, 30, None, None);
    app.operations.current = Some(OperationState {
        kind: OperationKind::Fetch,
        started: Instant::now(),
        output: Vec::new(),
        drawer_open: false,
        scroll: 0,
        active: true,
        ansi_escape: false,
    });

    app.append_operation_output(b"plain\x1b[31mred\x1b[0m\0\n");
    assert_eq!(
        app.operations.current.as_ref().expect("operation").output,
        b"plainred\n"
    );

    app.append_operation_output(&vec![b'x'; OPERATION_OUTPUT_LIMIT + 64]);
    assert_eq!(
        app.operations
            .current
            .as_ref()
            .expect("operation")
            .output
            .len(),
        OPERATION_OUTPUT_LIMIT,
    );
}

#[test]
fn fetch_waits_for_operations_but_not_for_a_refresh() {
    let temp = tempfile::tempdir().expect("temporary repository");
    init_repo(temp.path());
    let mut app = TestApp::new(temp.path().to_path_buf(), View::Status, 30, None, None);
    assert!(
        app.refresh.status_in_flight,
        "start queues the first refresh"
    );
    let fetch = || KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE);

    // The repository worker runs the fetch after the refresh.
    assert!(app.handle_key(fetch()));
    let operation = app.operations.current.as_ref().expect("fetch started");
    assert!(operation.kind == OperationKind::Fetch);
    assert!(app.chrome.message.is_none());

    assert!(app.handle_key(fetch()));
    assert_eq!(
        app.chrome.message.as_deref(),
        Some("Wait for the current operation before fetching")
    );
}

#[test]
fn accepted_writes_block_quit_but_accepted_reads_do_not() {
    let now = Instant::now();
    let mut app = App::new(unopened_settings(), View::Status, now);
    let send = |app: &mut App, message| {
        app.update(message, now, 8, RenderMetrics::default())
            .effects
    };
    let key = |code| Message::Input(Input::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    let completed = |completion| Message::Repository(RepositoryMessage::Completed(completion));
    send(&mut app, Message::Start);
    send(
        &mut app,
        completed(Completion::Status {
            generation: 1,
            unstaged: vec![StatusItem {
                path: "file.txt".into(),
                status: StatusItemType::Modified,
            }],
            staged: Vec::new(),
            renames: Vec::new(),
            revert: RevertStatus::None,
        }),
    );

    let staged = send(&mut app, key(KeyCode::Enter));
    assert!(matches!(
        staged.as_slice(),
        [Effect::Repository(Command::Mutate {
            mutation: Mutation::Edit(FileEdit {
                action: EditAction::Stage,
                ..
            }),
            ..
        })]
    ));
    assert_eq!(app.operations.queued_writes, 1);
    send(&mut app, key(KeyCode::Char('q')));
    assert!(!app.quit);
    assert_eq!(
        app.chrome.message.as_deref(),
        Some("Repository change still running; wait to quit")
    );

    // The answer queues a refresh, which only reads.
    let reloaded = send(
        &mut app,
        completed(Completion::Mutation {
            result: Ok(()),
            reworded: None,
        }),
    );
    assert!(matches!(
        reloaded.as_slice(),
        [Effect::Repository(Command::Refresh { generation: 2 })]
    ));
    assert_eq!(app.operations.queued_writes, 0);
    assert!(app.refresh.status_in_flight);
    send(&mut app, key(KeyCode::Char('q')));
    assert!(app.quit);
}

fn send(app: &mut App, message: Message) -> Vec<Effect> {
    app.update(message, Instant::now(), 8, RenderMetrics::default())
        .effects
}

fn key(code: KeyCode) -> Message {
    Message::Input(Input::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

fn completed(completion: Completion) -> Message {
    Message::Repository(RepositoryMessage::Completed(completion))
}

/// An app whose first Status refresh answered with one staged file and a dirty review draft.
fn app_with_review_draft() -> App {
    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    send(&mut app, Message::Start);
    send(
        &mut app,
        completed(Completion::Status {
            generation: 1,
            unstaged: Vec::new(),
            staged: vec![StatusItem {
                path: "file.txt".into(),
                status: StatusItemType::Modified,
            }],
            renames: Vec::new(),
            revert: RevertStatus::None,
        }),
    );
    app.review
        .add(
            "keep".into(),
            Target::File {
                path: "file.txt".into(),
            },
            None,
        )
        .expect("note added");
    assert!(app.review.dirty());
    app
}

#[test]
fn accepting_a_discard_still_waits_for_a_write_queued_behind_the_prompt() {
    let mut app = app_with_review_draft();
    let preparing = send(
        &mut app,
        Message::External(ExternalReply::Edited {
            target: EditTarget::Commit {
                id: "abc".into(),
                previous_message: "old".into(),
            },
            result: Ok("new".into()),
        }),
    );
    assert!(matches!(
        preparing.as_slice(),
        [Effect::Repository(Command::PrepareReword { .. })]
    ));

    // The pending preview only reads, so quitting may discard the draft.
    send(&mut app, key(KeyCode::Char('q')));
    assert!(app.chrome.quit_confirmation);

    // The preview arrives and its confirmation covers the quit prompt.
    send(
        &mut app,
        completed(Completion::RewordPrepared(Ok(RewordPreview {
            id: 7,
            prompt: "Rewrite one commit?".into(),
        }))),
    );
    let applying = send(&mut app, key(KeyCode::Char('y')));
    assert!(matches!(
        applying.as_slice(),
        [Effect::Repository(Command::ApplyReword { preview: 7 })]
    ));
    assert_eq!(app.operations.queued_writes, 1);
    assert!(
        app.chrome.quit_confirmation,
        "the quit prompt is still open"
    );

    // Accepting the still-open discard would stop the worker before the reword runs.
    send(&mut app, key(KeyCode::Char('y')));
    assert!(!app.quit);
    assert!(!app.chrome.quit_confirmation);
    assert_eq!(
        app.chrome.message.as_deref(),
        Some("Repository change still running; wait to quit")
    );

    // Once the reword answers, only the refresh it queued is pending, and that only reads.
    send(
        &mut app,
        completed(Completion::Mutation {
            result: Ok(()),
            reworded: Some("abc".into()),
        }),
    );
    assert_eq!(app.operations.queued_writes, 0);
    assert!(app.refresh.status_in_flight);
    send(&mut app, key(KeyCode::Char('q')));
    assert!(app.chrome.quit_confirmation);
    send(&mut app, key(KeyCode::Char('y')));
    assert!(app.quit);
}

#[test]
fn quitting_may_abandon_commit_preparation_but_not_the_commit() {
    let mut app = app_with_review_draft();
    app.status.focus = Focus::Staged;
    let preparing = send(&mut app, key(KeyCode::Char('c')));
    assert!(matches!(
        preparing.as_slice(),
        [Effect::Repository(Command::PrepareCommit { amend: false })]
    ));
    // Preparation still shows as a running commit that other operations wait for.
    assert!(app.operations.running());
    send(&mut app, key(KeyCode::Char('f')));
    assert_eq!(
        app.chrome.message.as_deref(),
        Some("Wait for the current operation before fetching")
    );

    // It only reads, so quit asks about the draft instead of waiting.
    send(&mut app, key(KeyCode::Char('q')));
    assert!(app.chrome.quit_confirmation);
    send(&mut app, key(KeyCode::Esc));
    assert!(!app.chrome.quit_confirmation);

    send(
        &mut app,
        completed(Completion::PreparedCommit {
            kind: CommitKind::Normal,
            message: String::new(),
        }),
    );
    assert!(!app.operations.preparing_commit);
    assert!(app.operations.commit_editor.is_some());
    send(&mut app, key(KeyCode::Char('x')));
    let submitted = send(
        &mut app,
        Message::Input(Input::Key(KeyEvent::new(
            KeyCode::Char('s'),
            KeyModifiers::CONTROL,
        ))),
    );
    assert!(matches!(
        submitted.as_slice(),
        [Effect::Repository(Command::Commit { .. })]
    ));

    // The submitted commit writes; hide the editor and quit must wait for it.
    send(&mut app, key(KeyCode::Esc));
    send(&mut app, key(KeyCode::Char('q')));
    assert!(!app.quit);
    assert!(!app.chrome.quit_confirmation);
    assert_eq!(
        app.chrome.message.as_deref(),
        Some("Operation still running · O show output")
    );
}
