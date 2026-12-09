use crate::app::{
    App, Input, Message, RenderMetrics, RenderState, View,
    chrome::{Confirm, Notice, Pager},
    operations::{
        CommitDraft, CommitEditor, ConfirmAction, Confirmation, OperationPhase, OperationState,
    },
    overlay::Foreground,
    state::PagerBounds,
    style::Palette,
    tests::{
        TestApp, buffer_rows, buffer_text, completed, input, key, press, reducer, send,
        unopened_settings,
    },
    text::TextBuffer,
    ui::chrome::draw_pager,
};
use crate::fixture::{git, init_repo, stage_and_commit};
use crate::repository::{
    CommitKind, Completion, MutationOutcome, OperationKind, RemoteOperation, RepositoryError,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend, text::Line};
use std::time::{Duration, Instant};

#[test]
fn the_retired_worktrees_view_opens_status() {
    let preferences: crate::preferences::Preferences =
        toml::from_str("view = \"worktrees\"").unwrap();
    assert_eq!(preferences.view, View::Status);
}

#[test]
fn help_swallows_view_keys() {
    let mut app = status_app();
    press(&mut app, KeyCode::Char('?'));
    assert!(matches!(app.foreground, Foreground::Pager(Pager::Help(_))));
    press(&mut app, KeyCode::Char('2'));
    assert_eq!(app.view, View::Status);
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.foreground, Foreground::None));
}

#[test]
fn pasted_commands_are_never_executed_and_messages_remain_multiline() {
    let mut app = status_app();
    assert!(send(&mut app, paste("q\n2\nf")).is_empty());
    assert!(!app.quit);
    assert_eq!(app.view, View::Status);

    app.operations.commit_draft = draft("");
    send(&mut app, paste("subject\r\n\r\nbody\u{1b}"));
    assert_eq!(message(&app), Some("subject\n\nbody"));
}

#[test]
fn a_rejected_commit_reopens_its_message() {
    let mut app = status_app();
    app.operations.commit_draft = draft("keep this message");
    app.operations.current = Some(running(OperationKind::Commit, Instant::now()));
    press(&mut app, KeyCode::Char('2'));
    assert!(app.operations.commit_draft.open_editor().is_none());

    send(
        &mut app,
        completed(Completion::OperationFinished {
            kind: OperationKind::Commit,
            result: Err(rootcause::Report::new(RepositoryError::Operation(
                "hook rejected commit",
            ))),
        }),
    );
    assert!(app.operations.commit_draft.open_editor().is_some());
    assert_eq!(message(&app), Some("keep this message"));
}

#[test]
fn failed_amend_preparation_releases_operation_and_preserves_draft() {
    let mut app = status_app();
    app.operations.commit_draft = draft("initial commit draft");
    send(
        &mut app,
        input(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL)),
    );
    assert!(app.operations.running());

    send(
        &mut app,
        completed(Completion::PrepareCommitFailed(rootcause::Report::new(
            RepositoryError::Operation("opening commit editor failed"),
        ))),
    );
    assert!(!app.operations.changing());
    assert!(app.operations.commit_draft.open_editor().is_some());
    assert_eq!(message(&app), Some("initial commit draft"));
    assert_eq!(app.chrome.message(), Some("opening commit editor failed"));
}

#[test]
fn a_running_commit_refuses_revert() {
    let mut app = status_app();
    app.operations.current = Some(running(OperationKind::Commit, Instant::now()));
    app.show_confirmation(Confirmation {
        title: "Revert commit",
        prompt: "Revert?".into(),
        action: ConfirmAction::ApproveRevert(0),
    });
    assert!(press(&mut app, KeyCode::Char('y')).is_empty());
    assert!(matches!(
        app.foreground,
        Foreground::Confirm(Confirm::Repository(_))
    ));
    assert_eq!(
        app.chrome.message(),
        Some("Wait for the current operation before changing the repository")
    );
}

#[test]
fn help_scroll_recovers_after_resize() {
    let mut app = status_app();
    app.foreground = Foreground::Pager(Pager::Help(50));
    let metrics = RenderMetrics {
        help: Some(PagerBounds {
            maximum: 5,
            page_height: 1,
        }),
        ..RenderMetrics::default()
    };
    app.update(input(key(KeyCode::Up)), Instant::now(), 0, metrics);
    assert!(matches!(app.foreground, Foreground::Pager(Pager::Help(4))));
}

#[test]
fn the_commit_editor_footer_shows_editor_keys() {
    let mut app = status_app();
    app.operations.commit_draft = draft("");
    let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
    terminal
        .draw(|frame| app.draw_footer(frame, frame.area(), &Palette::for_test()))
        .unwrap();
    let text = buffer_text(terminal.backend().buffer());
    assert!(text.contains("ctrl-s commit"));
    assert!(!text.contains("? all keys"));
}

#[test]
fn help_indents_wrapped_labels_under_their_first_line() {
    let app = status_app();
    let mut terminal = Terminal::new(TestBackend::new(40, 200)).unwrap();
    terminal
        .draw(|frame| app.draw_help(frame, &mut RenderState::default(), 0, &Palette::for_test()))
        .unwrap();
    let indent = " ".repeat(23);
    let rows = buffer_rows(terminal.backend().buffer());
    assert!(
        rows.iter().any(|row| row
            .strip_prefix(&indent)
            .is_some_and(|label| !label.starts_with(' '))),
        "{rows:#?}"
    );
}

#[test]
fn narrow_history_footer_keeps_the_original_hint_budget() {
    let app = App::new(unopened_settings(), View::History, Instant::now());
    let mut terminal = Terminal::new(TestBackend::new(30, 4)).unwrap();
    terminal
        .draw(|frame| app.draw_test(frame, &mut RenderState::default()))
        .unwrap();
    assert_eq!(
        buffer_rows(terminal.backend().buffer())
            .last()
            .map(String::as_str),
        Some(" / search · ? all keys"),
    );
}

#[test]
fn pager_clamps_scroll_and_fills_the_rule_by_display_width() {
    let bounds = |maximum| {
        Some(PagerBounds {
            maximum,
            page_height: 1,
        })
    };
    assert_eq!(draw_log(1, 1).0, bounds(2));

    let (drawn, rows) = draw_log(20, 4);
    assert_eq!(drawn, bounds(2));
    assert_eq!(rows.get(1).map(String::as_str), Some("last"));
    assert_eq!(
        rows.get(2).map(String::as_str),
        Some("───────────── 100% ─")
    );
}

/// Draws three-line log pager scrolled past its end.
fn draw_log(width: u16, height: u16) -> (Option<PagerBounds>, Vec<String>) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut bounds = None;
    terminal
        .draw(|frame| {
            bounds = Some(draw_pager(
                frame,
                "log",
                ["first", "second", "last"].map(Line::raw).into(),
                u16::MAX,
                &Palette::for_test(),
            ));
        })
        .unwrap();
    (bounds, buffer_rows(terminal.backend().buffer()))
}

#[test]
fn opening_log_and_scrolling_in_one_batch_uses_previous_log_bounds() {
    let now = Instant::now();
    let mut app = App::new(unopened_settings(), View::Status, now);
    app.operations.current = Some(OperationState {
        output: b"remote output\n".repeat(150),
        ..running(OperationKind::Fetch, now)
    });
    let mut terminal = Terminal::new(TestBackend::new(100, 100)).unwrap();
    let mut render = RenderState::default();
    let press = |app: &mut App, code, metrics| {
        app.update(input(key(code)), now, 0, metrics);
    };
    press(&mut app, KeyCode::Char('O'), RenderMetrics::default());
    terminal
        .draw(|frame| app.draw_test(frame, &mut render))
        .unwrap();
    let log_presented = render.take_metrics(RenderMetrics::default());
    let expected = log_presented
        .operation_log
        .unwrap()
        .maximum
        .checked_sub(1)
        .unwrap();
    press(&mut app, KeyCode::Esc, log_presented);
    press(&mut app, KeyCode::Char('?'), log_presented);
    terminal
        .draw(|frame| app.draw_test(frame, &mut render))
        .unwrap();
    let help_presented = render.take_metrics(log_presented);
    assert_eq!(help_presented.help.unwrap().maximum, 0);

    for code in [KeyCode::Esc, KeyCode::Char('O'), KeyCode::Up] {
        press(&mut app, code, help_presented);
    }
    assert!(
        matches!(app.foreground, Foreground::Pager(Pager::OperationLog(scroll)) if scroll == expected)
    );
}

#[test]
fn enter_in_status_diff_stages_the_selected_hunk() {
    let temp = tempfile::tempdir().unwrap();
    init_repo(temp.path());
    let file = temp.path().join("file.txt");
    std::fs::write(&file, "before\n").unwrap();
    stage_and_commit(temp.path(), "file.txt", "initial");
    std::fs::write(&file, "after\n").unwrap();
    let mut app = TestApp::new(temp.path().to_owned(), View::Status);
    app.pump_until(|app| app.diff.file().is_some());
    assert!(reducer(&mut app, 1).enter_diff(false));
    app.diff.selected = 0;
    assert!(app.press(KeyCode::Enter));
    let reply = app.pump_until_reply(|reply| matches!(reply, Completion::Mutation { .. }));
    let Completion::Mutation { result, .. } = reply else {
        panic!("expected the staging reply");
    };
    let outcome = result.expect("staging the selected hunk should succeed");
    assert!(matches!(outcome, MutationOutcome::Applied), "{outcome:?}");
    assert_eq!(git(temp.path(), &["show", ":file.txt"]), "after\n");
}

#[test]
fn activity_line_reports_running_finished_and_failed_work() {
    let mut app = status_app();
    let started = Instant::now();
    app.operations.current = Some(running(OperationKind::Push, started));
    let now = started.checked_add(Duration::from_secs(3)).unwrap();
    let palette = Palette::for_test();
    let line = |app: &App| {
        let mut terminal = Terminal::new(TestBackend::new(80, 1)).unwrap();
        terminal
            .draw(|frame| app.draw_activity(frame, frame.area(), now, &palette))
            .unwrap();
        buffer_text(terminal.backend().buffer())
    };
    let set_phase = |app: &mut App, phase| {
        app.operations.current.as_mut().unwrap().phase = phase;
    };
    assert!(line(&app).contains("Pushing (3s · O log)"));
    // Stopped without finishing, as commit preparation leaves it.
    set_phase(&mut app, OperationPhase::LogOnlyCommit);
    assert_eq!(line(&app).trim(), "");
    let finished = |outcome| OperationPhase::Finished {
        kind: OperationKind::Push,
        at: started + Duration::from_secs(2),
        outcome,
    };
    set_phase(&mut app, finished(Ok(())));
    assert!(line(&app).contains("✓ Push finished (2s · O log)"));
    set_phase(&mut app, finished(Err("remote rejected main".into())));
    app.chrome.notify(Notice::error("remote rejected main"));
    assert!(line(&app).contains("✗ Push failed · remote rejected main (O log)"));
    app.chrome.notify("Comment saved");
    assert!(line(&app).contains("Comment saved"));
    assert!(!line(&app).contains("failed"));
}

#[test]
fn confirmations_show_their_question_and_choices() {
    let mut app = status_app();
    app.show_confirmation(Confirmation {
        title: "Confirm push",
        prompt: "Push using this repository's configured remote and refspecs?".into(),
        action: ConfirmAction::ApproveOperation(RemoteOperation::Push),
    });
    let rows = screen(&app);
    for expected in [
        "  Confirm push",
        "  Push using this repository's configured remote and refspecs?",
        "  › 1. Yes  (y)",
        "    2. No  (n)",
    ] {
        assert!(rows.iter().any(|row| row == expected), "{rows:#?}");
    }
}

#[test]
fn the_commit_sheet_shows_the_message_and_counts_the_subject() {
    let mut app = status_app();
    app.operations.commit_draft =
        draft("A subject that is quite a lot longer than fifty chars\n\nbody");
    let rows = screen(&app);
    assert!(rows.iter().any(|row| row.starts_with("  Commit  ")));
    assert!(
        rows.iter()
            .any(|row| row == "  › A subject that is quite a lot longer than fifty chars")
    );
    assert!(rows.iter().any(|row| row == "    body▏"));
    assert!(
        rows.last()
            .expect("the footer is on screen")
            .ends_with("subject 53 / 50")
    );
}

fn status_app() -> App {
    App::new(unopened_settings(), View::Status, Instant::now())
}

fn screen(app: &App) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| app.draw_test(frame, &mut RenderState::default()))
        .unwrap();
    buffer_rows(terminal.backend().buffer())
}

fn paste(text: &str) -> Message {
    Message::Input(Input::Paste(text.to_owned()))
}

fn draft(message: &str) -> CommitDraft {
    CommitDraft::Open(CommitEditor {
        kind: CommitKind::Normal,
        message: TextBuffer::new(message.to_owned()),
    })
}

/// Commit draft's message, shown or hidden.
fn message(app: &App) -> Option<&str> {
    app.operations
        .commit_draft
        .editor()
        .map(|editor| editor.message.text())
}

fn running(kind: OperationKind, started: Instant) -> OperationState {
    OperationState {
        phase: OperationPhase::Running(kind),
        started,
        output: Vec::new(),
        ansi_escape: false,
    }
}
