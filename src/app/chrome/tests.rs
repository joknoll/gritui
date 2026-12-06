use crate::app::{
    View,
    chrome::Pager,
    input::Modal,
    operations::{CommitEditor, ConfirmAction, Confirmation, OperationPhase, OperationState},
    tests::{TestApp, loaded_status_diff},
};
use crate::fixture::{git, init_repo, stage_and_commit};
use crate::repository::{CommitKind, Completion, FileDiff, OperationKind};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};
use std::time::{Duration, Instant};

#[test]
fn chrome_hides_unfinished_view_and_path_at_supported_sizes() {
    let (_temp, app) = super::super::tests::history_app(0);
    for (width, height) in [(80, 24), (120, 32), (160, 48), (5, 3), (1, 1)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| app.draw(frame, &mut super::super::RenderState::default()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert!(!text.contains("Worktrees"));
        assert!(!text.contains(&app.settings.root.display().to_string()));
        if width >= 80 {
            assert!(text.contains("Status   History   Files"));
            assert!(text.contains("? all keys"));
        }
    }
}

#[test]
fn help_is_modal_and_legacy_view_falls_back_to_status() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    let state: crate::preferences::Preferences = toml::from_str("view = \"worktrees\"").unwrap();
    assert_eq!(state.view, View::Status);
    assert_eq!(
        state.status_pane_percent, None,
        "the configured width applies"
    );
    app.handle(Event::Key(KeyEvent::new(
        KeyCode::Char('4'),
        KeyModifiers::NONE,
    )));
    assert_eq!(app.view, View::Status);
    app.handle(Event::Key(KeyEvent::new(
        KeyCode::Char('?'),
        KeyModifiers::NONE,
    )));
    assert!(matches!(app.chrome.pager, Some(Pager::Help(_))));
    app.handle(Event::Key(KeyEvent::new(
        KeyCode::Char('2'),
        KeyModifiers::NONE,
    )));
    assert_eq!(app.view, View::Status);
    app.handle(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
    assert!(app.chrome.pager.is_none());
    assert!(!app.quit);
}

#[test]
fn pasted_commands_are_never_executed_and_messages_remain_multiline() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    app.handle(Event::Paste("q\n2\nf".into()));
    assert!(!app.quit);
    assert_eq!(app.view, View::Status);
    app.operations.commit_editor = Some(CommitEditor {
        visible: true,
        kind: CommitKind::Normal,
        message: String::new(),
    });
    app.handle(Event::Paste("subject\r\n\r\nbody\u{1b}".into()));
    assert_eq!(
        app.operations.commit_editor.as_ref().unwrap().message,
        "subject\n\nbody"
    );
    assert!(!app.operations.changing());
}

#[test]
fn running_commit_allows_browsing_and_restores_failed_message() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    app.operations.commit_editor = Some(CommitEditor {
        visible: true,
        kind: CommitKind::Normal,
        message: "keep this message".into(),
    });
    app.operations.current = Some(OperationState {
        phase: OperationPhase::Running(OperationKind::Commit),
        started: Instant::now(),
        output: Vec::new(),
        ansi_escape: false,
    });
    app.handle(Event::Key(KeyEvent::new(
        KeyCode::Char('2'),
        KeyModifiers::NONE,
    )));
    assert_eq!(app.view, View::History);
    assert!(!app.operations.commit_editor.as_ref().unwrap().visible);
    app.handle(Event::Paste("must not edit a running commit".into()));
    app.handle(Event::Key(KeyEvent::new(
        KeyCode::Char('q'),
        KeyModifiers::NONE,
    )));
    assert!(!app.quit);
    assert_eq!(
        app.operations.commit_editor.as_ref().unwrap().message,
        "keep this message"
    );
    app.complete(Completion::OperationFinished {
        kind: OperationKind::Commit,
        result: Err(rootcause::Report::new(
            crate::repository::RepositoryError::Operation("hook rejected commit"),
        )),
    });
    assert!(app.operations.commit_editor.as_ref().unwrap().visible);
    assert_eq!(
        app.operations.commit_editor.as_ref().unwrap().message,
        "keep this message"
    );
    app.operations.current.as_mut().unwrap().phase = OperationPhase::Running(OperationKind::Commit);
    app.operations.commit_editor.as_mut().unwrap().visible = false;
    app.complete(Completion::OperationFinished {
        kind: OperationKind::Commit,
        result: Ok(()),
    });
    assert!(app.operations.commit_editor.is_none());
}

#[test]
fn failed_amend_preparation_releases_operation_and_preserves_draft() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    while app.refresh.status_in_flight {
        let completion = app
            .runtime
            .repository
            .completions
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        app.complete(completion);
    }
    app.operations.commit_editor = Some(CommitEditor {
        visible: true,
        kind: CommitKind::Normal,
        message: "initial commit draft".into(),
    });
    assert!(app.prepare_commit(true));
    app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
    app.complete(Completion::RefreshFailed {
        generation: app.refresh.generation,
        error: rootcause::Report::new(crate::repository::RepositoryError::Operation(
            "background refresh failed",
        )),
    });
    assert!(app.operations.running());
    while app.operations.running() {
        let completion = app
            .runtime
            .repository
            .completions
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        app.complete(completion);
    }
    assert!(!app.operations.changing());
    assert!(app.operations.commit_editor.as_ref().unwrap().visible);
    assert_eq!(
        app.operations.commit_editor.as_ref().unwrap().message,
        "initial commit draft"
    );
    assert!(
        app.chrome
            .message
            .as_ref()
            .unwrap()
            .contains("opening commit editor failed")
    );
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
    assert!(app.quit);
}

#[test]
fn running_commit_blocks_revert_and_modal_paste_cannot_change_failed_message() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    app.operations.commit_editor = Some(CommitEditor {
        visible: true,
        kind: CommitKind::Normal,
        message: "preserved message".into(),
    });
    app.operations.commit_editor.as_mut().unwrap().visible = false;
    app.operations.current = Some(OperationState {
        phase: OperationPhase::Running(OperationKind::Commit),
        started: Instant::now(),
        output: Vec::new(),
        ansi_escape: false,
    });
    app.show_confirmation(Confirmation {
        title: "Revert commit",
        prompt: "Revert?".into(),
        action: ConfirmAction::ApproveRevert(0),
    });
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(app.modal(), Some(Modal::Confirmation(_))));
    assert!(
        app.chrome
            .message
            .as_ref()
            .unwrap()
            .contains("Wait for the current operation")
    );
    app.chrome.prompt = None;
    app.history.action_menu = Some(0);
    app.complete(Completion::OperationFinished {
        kind: OperationKind::Commit,
        result: Err(rootcause::Report::new(
            crate::repository::RepositoryError::Operation("hook rejected commit"),
        )),
    });
    while app.refresh.status_in_flight {
        let completion = app
            .runtime
            .repository
            .completions
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        app.complete(completion);
    }
    assert!(!app.handle_paste("unexpected paste"));
    assert_eq!(
        app.operations.commit_editor.as_ref().unwrap().message,
        "preserved message"
    );
}

#[test]
fn help_scroll_recovers_after_resize_and_editor_hints_match_bindings() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    app.chrome.pager = Some(Pager::Help(50));
    app.context.metrics.pager_max_scroll = 5;
    app.handle_pager_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert!(matches!(app.chrome.pager, Some(Pager::Help(4))));
    app.chrome.pager = None;
    app.operations.commit_editor = Some(CommitEditor {
        visible: true,
        kind: CommitKind::Normal,
        message: String::new(),
    });
    let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
    terminal
        .draw(|frame| app.draw_footer(frame, frame.area()))
        .unwrap();
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert!(text.contains("ctrl-s commit"));
    assert!(!text.contains("? all keys"));
}

#[test]
fn status_file_switch_clears_old_diff_before_completion() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    app.status.unstaged_tree.replace(
        ["old", "new"].map(|path| {
            (
                path.as_bytes().to_vec(),
                crate::repository::StatusItemType::Modified,
            )
        }),
        crate::paths::Expansion::Expanded,
    );
    app.status.unstaged_tree.select_file(b"new");
    app.diff
        .open(loaded_status_diff("old", FileDiff::default()));
    app.request_selected_diff();
    assert!(app.diff.file().is_none());
    assert_eq!(app.diff.status_key().unwrap().path, "new");
}

#[test]
fn enter_in_status_diff_stages_the_selected_hunk() {
    let temp = tempfile::tempdir().unwrap();
    init_repo(temp.path());
    let file = temp.path().join("file.txt");
    std::fs::write(&file, "before\n").unwrap();
    stage_and_commit(temp.path(), "file.txt", "initial");
    std::fs::write(&file, "after\n").unwrap();
    let mut app = TestApp::new(temp.path().to_owned(), View::Status, 30, None, None);
    while app.diff.file().is_none() {
        let completion = app
            .runtime
            .repository
            .completions
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        app.complete(completion);
    }
    assert!(app.enter_diff(false));
    app.diff.selected = 0;
    assert!(app.handle(Event::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE
    ))));
    loop {
        let completion = app
            .runtime
            .repository
            .completions
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        if let Completion::Mutation { result, .. } = &completion {
            assert!(result.is_ok(), "{result:?}");
            break;
        }
        app.complete(completion);
    }
    assert_eq!(git(temp.path(), &["show", ":file.txt"]), "after\n");
}

#[test]
fn activity_line_reports_running_finished_and_failed_work() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    let started = app.context.now;
    app.operations.current = Some(OperationState {
        phase: OperationPhase::Running(OperationKind::Push),
        started,
        output: Vec::new(),
        ansi_escape: false,
    });
    app.context.now = started + Duration::from_secs(3);
    let line = |app: &crate::app::App| {
        let mut terminal = Terminal::new(TestBackend::new(80, 1)).unwrap();
        terminal
            .draw(|frame| app.draw_activity(frame, frame.area()))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect::<String>()
    };
    assert!(line(&app).contains("Pushing (3s · O log)"));
    let operation = app.operations.current.as_mut().unwrap();
    operation.phase = OperationPhase::LogOnlyCommit;
    // Stopped without finishing, as commit preparation leaves it.
    assert_eq!(line(&app).trim(), "");
    let operation = app.operations.current.as_mut().unwrap();
    operation.phase = OperationPhase::Finished {
        kind: OperationKind::Push,
        at: started + Duration::from_secs(2),
        outcome: Ok(()),
    };
    assert!(line(&app).contains("✓ Push finished (2s · O log)"));
    let operation = app.operations.current.as_mut().unwrap();
    operation.phase = OperationPhase::Finished {
        kind: OperationKind::Push,
        at: started + Duration::from_secs(2),
        outcome: Err("remote rejected main".into()),
    };
    app.chrome.message = Some("remote rejected main".into());
    assert!(line(&app).contains("✗ Push failed · remote rejected main (O log)"));
    app.chrome.message = Some("Comment saved".into());
    assert!(line(&app).contains("Comment saved"));
    assert!(!line(&app).contains("failed"));
}

#[test]
fn prompts_and_the_commit_message_share_one_sheet_above_the_activity_line() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    let screen = |app: &crate::app::App| {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| app.draw(frame, &mut super::super::RenderState::default()))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..24)
            .map(|y| {
                (0..80)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect::<Vec<_>>()
    };
    app.show_confirmation(Confirmation {
        title: "Confirm push",
        prompt: "Push using this repository's configured remote and refspecs?".into(),
        action: ConfirmAction::ApprovePush,
    });
    let rows = screen(&app);
    // The sheet ends with a blank row right above the activity line.
    assert_eq!(rows[16], "  Confirm push");
    assert_eq!(
        rows[17],
        "  Push using this repository's configured remote and refspecs?"
    );
    assert_eq!(rows[19], "  › 1. Yes  (y)");
    assert_eq!(rows[20], "    2. No  (n)");
    assert_eq!(rows[21], "");
    app.chrome.prompt = None;
    app.operations.commit_editor = Some(CommitEditor {
        visible: true,
        kind: CommitKind::Normal,
        message: "A subject that is quite a lot longer than fifty chars\n\nbody".into(),
    });
    let rows = screen(&app);
    assert!(rows.iter().any(|row| row.starts_with("  Commit  ")));
    assert!(
        rows.iter()
            .any(|row| row == "  › A subject that is quite a lot longer than fifty chars")
    );
    assert!(rows.iter().any(|row| row == "    body▏"));
    assert!(rows[23].ends_with("subject 53 / 50"));
}
