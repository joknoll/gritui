use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::{Duration, Instant};

use crate::{
    app::{
        App, Effect, Input, Message, RenderMetrics, RepositoryMessage, View,
        chrome::Confirm,
        operations::{
            ConfirmAction, Confirmation, OperationPhase, OperationState,
            update::OPERATION_OUTPUT_LIMIT,
        },
        overlay::Foreground,
        review::{ReviewPath, Target},
        status::Focus,
        tests::{TestApp, unopened_settings},
        update::{EditTarget, ExternalReply},
    },
    fixture::init_repo,
    repository::{
        Command, CommitKind, Completion, EditAction, FileEdit, HistoryPage, Mutation,
        MutationOutcome, OperationKind, RemoteOperation, RepositoryError, RevertCommand,
        RevertEvent, RevertStatus, StatusItem, StatusItemType,
    },
};

#[test]
fn operation_output_is_sanitized_and_bounded() {
    let temp = tempfile::tempdir().expect("temporary repository");
    init_repo(temp.path());
    let mut app = TestApp::new(temp.path().to_path_buf(), View::Status, 30, None, None);
    app.operations.current = Some(OperationState {
        phase: OperationPhase::Running(OperationKind::Fetch),
        started: Instant::now(),
        output: Vec::new(),
        ansi_escape: false,
    });

    app.complete(Completion::OperationOutput(
        b"plain\x1b[31mred\x1b[0m\0\n".to_vec(),
    ));
    assert_eq!(
        app.operations.current.as_ref().expect("operation").output,
        b"plainred\n"
    );

    app.complete(Completion::OperationOutput(vec![
        b'x';
        OPERATION_OUTPUT_LIMIT + 64
    ]));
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
    assert!(operation.phase.kind() == OperationKind::Fetch);
    assert!(app.chrome.message().is_none());

    assert!(app.handle_key(fetch()));
    assert_eq!(
        app.chrome.message(),
        Some("Wait for the current operation before fetching")
    );
}

#[test]
fn operation_updates_use_their_own_budget_and_time() {
    let now = Instant::now();
    let mut app = App::new(unopened_settings(), View::Status, now);
    let metrics = RenderMetrics::default();
    let fetch = || key(KeyCode::Char('f'));
    assert!(app.update(fetch(), now, 0, metrics).effects.is_empty());
    assert!(app.operations.current.is_none());

    let started = now.checked_add(Duration::from_secs(1)).unwrap();
    let accepted = app.update(fetch(), started, 1, metrics);
    assert!(matches!(
        accepted.effects.as_slice(),
        [Effect::Repository(Command::Operate(RemoteOperation::Fetch))]
    ));
    assert_eq!(app.operations.current.as_ref().unwrap().started, started);

    let finished = started.checked_add(Duration::from_secs(2)).unwrap();
    let completed = app.update(
        completed(Completion::OperationFinished {
            kind: OperationKind::Fetch,
            result: Ok(()),
        }),
        finished,
        0,
        metrics,
    );
    assert!(completed.effects.is_empty());
    assert!(matches!(
        app.operations.current.as_ref().unwrap().phase,
        OperationPhase::Finished { at, .. } if at == finished
    ));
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
            head: "main".into(),
            generation: 1,
            tracking: String::new(),
            unstaged: vec![StatusItem {
                path: "file.txt".into(),
                status: StatusItemType::Modified,
            }],
            staged: Vec::new(),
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
    let [Effect::Repository(Command::Mutate { receipt, .. })] = staged.as_slice() else {
        panic!("showing the stage write");
    };
    assert_eq!(app.operations.queued_write_count(), 1);
    send(&mut app, key(KeyCode::Char('q')));
    assert!(!app.quit);
    assert_eq!(
        app.chrome.message(),
        Some("Repository change still running; wait to quit")
    );

    let unmatched = send(
        &mut app,
        completed(Completion::Mutation {
            receipt: crate::repository::WriteReceipt::default(),
            result: Ok(MutationOutcome::Applied),
        }),
    );
    assert!(unmatched.is_empty());
    assert_eq!(app.operations.queued_write_count(), 1);

    // The answer queues a refresh, which only reads.
    let reloaded = send(
        &mut app,
        completed(Completion::Mutation {
            receipt: *receipt,
            result: Ok(MutationOutcome::Applied),
        }),
    );
    assert!(matches!(
        reloaded.as_slice(),
        [Effect::Repository(Command::Refresh { generation: 2 })]
    ));
    assert!(!app.operations.has_queued_writes());
    assert!(app.refresh.status_in_flight);
    send(&mut app, key(KeyCode::Char('q')));
    assert!(app.quit);
}

#[test]
fn denied_mutation_refresh_retries_history_and_branches_after_retiring_the_receipt() {
    let now = Instant::now();
    let metrics = RenderMetrics::default();
    for succeeds in [true, false] {
        let mut app = app_after_first_status(View::History, now);
        app.update(
            completed(Completion::History {
                generation: 1,
                cursor: None,
                page: Ok(HistoryPage {
                    entries: Vec::new(),
                    next: None,
                }),
            }),
            now,
            3,
            metrics,
        );
        app.show_confirmation(Confirmation {
            title: "Create branch",
            prompt: "Create topic?".into(),
            action: ConfirmAction::CreateBranch {
                name: "topic".into(),
                target: "abcdef12".into(),
            },
        });
        let accepted = app.update(key(KeyCode::Char('y')), now, 1, metrics);
        let [Effect::Repository(Command::Mutate { receipt, .. })] = accepted.effects.as_slice()
        else {
            panic!("expected a branch write");
        };
        assert_eq!(app.operations.queued_write_count(), 1);

        let result = if succeeds {
            Ok(MutationOutcome::Applied)
        } else {
            Err(rootcause::Report::new(RepositoryError::Operation(
                "branch write failed",
            )))
        };
        let finished_at = now.checked_add(Duration::from_secs(1)).unwrap();
        let finished = app.update(
            completed(Completion::Mutation {
                receipt: *receipt,
                result,
            }),
            finished_at,
            0,
            metrics,
        );
        assert!(finished.changed);
        assert!(finished.effects.is_empty());
        assert!(!app.operations.has_queued_writes());
        assert_eq!(app.refresh.generation, 1);
        assert_eq!(app.history.generation, Some(1));
        assert!(!app.refresh.status_in_flight);
        assert_eq!(app.refresh.last_fallback, now);

        let full = app.update(Message::Tick, finished_at, 0, metrics);
        assert!(!full.changed);
        assert!(full.effects.is_empty());

        let retry_at = now.checked_add(Duration::from_secs(2)).unwrap();
        let retry = app.update(Message::Tick, retry_at, 3, metrics);
        assert!(retry.changed);
        assert!(matches!(
            retry.effects.as_slice(),
            [
                Effect::Repository(Command::Refresh { generation: 2 }),
                Effect::Repository(Command::History {
                    generation: 2,
                    cursor: None
                }),
                Effect::Repository(Command::Branches { generation: 2 }),
            ]
        ));
        assert_eq!(app.refresh.last_fallback, retry_at);
        assert_eq!(app.history.generation, Some(2));
    }
}

#[test]
fn clean_revert_queues_history_only_after_the_new_status_generation_is_admitted() {
    let now = Instant::now();
    let metrics = RenderMetrics::default();
    for slots in [0, 1, 2] {
        let mut app = app_after_first_status(View::Status, now);
        app.show_confirmation(Confirmation {
            title: "Revert commit",
            prompt: "Revert this commit?".into(),
            action: ConfirmAction::ApproveRevert(42),
        });
        let accepted = app.update(key(KeyCode::Char('y')), now, 1, metrics);
        assert!(matches!(
            accepted.effects.as_slice(),
            [Effect::Repository(Command::Revert(RevertCommand::Approve(
                42
            )))]
        ));
        let finished = app.update(
            completed(Completion::Revert(RevertEvent::Finished(Ok(
                RevertStatus::None,
            )))),
            now,
            slots,
            metrics,
        );
        assert!(!app.operations.running());
        assert_eq!(app.chrome.message(), Some("Revert committed"));

        let admitted = if slots == 0 {
            assert!(finished.effects.is_empty());
            assert_eq!(app.refresh.generation, 1);
            assert!(app.history.generation.is_none());
            app.update(Message::Tick, now, 2, metrics)
        } else {
            finished
        };
        if slots == 1 {
            assert!(matches!(
                admitted.effects.as_slice(),
                [Effect::Repository(Command::Refresh { generation: 2 })]
            ));
        } else {
            assert!(matches!(
                admitted.effects.as_slice(),
                [
                    Effect::Repository(Command::Refresh { generation: 2 }),
                    Effect::Repository(Command::History {
                        generation: 2,
                        cursor: None
                    }),
                ]
            ));
        }
    }
}

fn app_after_first_status(view: View, now: Instant) -> App {
    let mut app = App::new(unopened_settings(), view, now);
    let metrics = RenderMetrics::default();
    app.update(Message::Start, now, 3, metrics);
    app.update(
        completed(Completion::Status {
            head: "main".into(),
            generation: 1,
            tracking: String::new(),
            unstaged: Vec::new(),
            staged: Vec::new(),
            revert: RevertStatus::None,
        }),
        now,
        3,
        metrics,
    );
    app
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
            head: "main".into(),
            generation: 1,
            tracking: String::new(),
            unstaged: Vec::new(),
            staged: vec![StatusItem {
                path: "file.txt".into(),
                status: StatusItemType::Modified,
            }],
            revert: RevertStatus::None,
        }),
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
fn late_reword_waits_for_the_open_push_confirmation_and_a_tick() {
    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    let old = request_reword(&mut app, "abc");
    let latest = request_reword(&mut app, "def");
    send(&mut app, key(KeyCode::Char('p')));
    send(&mut app, reword_preview(old));
    assert!(app.chrome.deferred_confirmations.is_empty());
    send(&mut app, reword_preview(latest));
    assert!(
        matches!(&app.foreground, Foreground::Confirm(Confirm::Repository(prompt)) if prompt.title == "Confirm push")
    );
    send(&mut app, key(KeyCode::Char('n')));
    assert!(!app.modal_open());
    assert!(send(&mut app, key(KeyCode::Char('y'))).is_empty());

    send(&mut app, Message::Tick);
    assert!(
        matches!(&app.foreground, Foreground::Confirm(Confirm::Repository(prompt)) if prompt.title == "Rewrite history")
    );
    assert!(matches!(
        send(&mut app, key(KeyCode::Char('y'))).as_slice(),
        [Effect::Repository(Command::ApplyReword { preview, .. })] if *preview == latest
    ));
    send(&mut app, key(KeyCode::Char('q')));
    assert!(!app.quit);
    assert_eq!(app.operations.queued_write_count(), 1);
}

#[test]
fn a_late_preview_leaves_the_quit_confirmation_in_place() {
    let mut app = app_with_review_draft();
    let revision = request_reword(&mut app, "abc");
    send(&mut app, key(KeyCode::Char('q')));
    send(&mut app, reword_preview(revision));
    assert!(matches!(app.foreground, Foreground::Confirm(Confirm::Quit)));
    assert!(send(&mut app, key(KeyCode::Char('y'))).is_empty());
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
        app.chrome.message(),
        Some("Wait for the current operation before fetching")
    );

    // It only reads, so quit asks about the draft instead of waiting.
    send(&mut app, key(KeyCode::Char('q')));
    assert!(matches!(app.foreground, Foreground::Confirm(Confirm::Quit)));
    send(&mut app, key(KeyCode::Esc));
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
    assert!(!matches!(
        app.foreground,
        Foreground::Confirm(Confirm::Quit)
    ));
    assert_eq!(
        app.chrome.message(),
        Some("Operation still running · O show output")
    );
}
