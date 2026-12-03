use super::fit;
use crate::app::{
    View,
    history::HistoryAction,
    operations::{CommitEditor, ConfirmAction, Confirmation, OperationState},
    tests::TestApp,
};
use crate::git_fixture::{git, init_repo, stage_and_commit};
use crate::repository::{CommitKind, Completion, DiffKey, FileDiff, OperationKind};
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
            assert!(text.contains("Status [1]"));
            assert!(text.contains("? Help"));
        }
    }
}

#[test]
fn help_is_modal_and_legacy_view_falls_back_to_status() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    let state: crate::ui_state::UiState = toml::from_str("view = \"worktrees\"").unwrap();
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
    assert!(app.chrome.help_open);
    app.handle(Event::Key(KeyEvent::new(
        KeyCode::Char('2'),
        KeyModifiers::NONE,
    )));
    assert_eq!(app.view, View::Status);
    app.handle(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
    assert!(!app.chrome.help_open);
    assert!(!app.quit);
}

#[test]
fn pasted_commands_are_never_executed_and_messages_remain_multiline() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    app.handle(Event::Paste("q\n2\nf".into()));
    assert!(!app.quit);
    assert_eq!(app.view, View::Status);
    app.operations.busy = false;
    app.operations.commit_editor = Some(CommitEditor {
        kind: CommitKind::Normal,
        message: String::new(),
    });
    app.handle(Event::Paste("subject\r\n\r\nbody\u{1b}".into()));
    assert_eq!(
        app.operations.commit_editor.as_ref().unwrap().message,
        "subject\n\nbody"
    );
    assert!(!app.operations.busy);
}

#[test]
fn truncation_respects_display_width_and_sanitizes_controls() {
    assert_eq!(fit("a界xyz", 4), "a界…");
    assert_eq!(fit("a\nb", 3), "a b");
    assert_eq!(fit("hello", 0), "");
}

#[test]
fn running_commit_allows_browsing_and_restores_failed_message() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    app.operations.commit_editor = Some(CommitEditor {
        kind: CommitKind::Normal,
        message: "keep this message".into(),
    });
    app.operations.current = Some(OperationState {
        kind: OperationKind::Commit,
        started: Instant::now(),
        output: Vec::new(),
        drawer_open: false,
        scroll: 0,
        active: true,
        ansi_escape: false,
    });
    app.handle(Event::Key(KeyEvent::new(
        KeyCode::Char('2'),
        KeyModifiers::NONE,
    )));
    assert_eq!(app.view, View::History);
    assert!(app.operations.commit_editor_hidden);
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
    assert!(!app.operations.commit_editor_hidden);
    assert_eq!(
        app.operations.commit_editor.as_ref().unwrap().message,
        "keep this message"
    );
    app.operations.current.as_mut().unwrap().active = true;
    app.operations.commit_editor_hidden = true;
    app.complete(Completion::OperationFinished {
        kind: OperationKind::Commit,
        result: Ok(()),
    });
    assert!(app.operations.commit_editor.is_none());
    assert!(!app.operations.commit_editor_hidden);
}

#[test]
fn failed_amend_preparation_releases_operation_and_preserves_draft() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    while app.operations.busy {
        let completion = app
            .runtime
            .repository
            .completions
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        app.complete(completion);
    }
    app.operations.commit_editor = Some(CommitEditor {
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
    assert!(app.operations.current.as_ref().unwrap().active);
    while app.operations.current.as_ref().unwrap().active {
        let completion = app
            .runtime
            .repository
            .completions
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        app.complete(completion);
    }
    assert!(!app.operations.busy);
    assert!(!app.operations.commit_editor_hidden);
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
        kind: CommitKind::Normal,
        message: "preserved message".into(),
    });
    app.operations.commit_editor_hidden = true;
    app.operations.current = Some(OperationState {
        kind: OperationKind::Commit,
        started: Instant::now(),
        output: Vec::new(),
        drawer_open: false,
        scroll: 0,
        active: true,
        ansi_escape: false,
    });
    // A background status completion can clear busy while the operation is active.
    app.operations.busy = false;
    app.operations.confirmation = Some(Confirmation {
        title: "Revert commit",
        prompt: "Revert?".into(),
        action: ConfirmAction::ApproveRevert(0),
    });
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(app.operations.confirmation.is_some());
    assert!(
        app.chrome
            .message
            .as_ref()
            .unwrap()
            .contains("Wait for the current operation")
    );
    app.operations.confirmation = None;
    app.history.actions = Some((vec![HistoryAction::Revert], 0));
    app.complete(Completion::OperationFinished {
        kind: OperationKind::Commit,
        result: Err(rootcause::Report::new(
            crate::repository::RepositoryError::Operation("hook rejected commit"),
        )),
    });
    while app.operations.busy {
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
    app.chrome.help_open = true;
    app.chrome.help_scroll = 50;
    app.context.metrics.help_max_scroll = 5;
    app.handle_help_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert_eq!(app.chrome.help_scroll, 4);
    app.chrome.help_open = false;
    app.operations.commit_editor = Some(CommitEditor {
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
    assert!(text.contains("Ctrl-s Commit"));
    assert!(!text.contains("? Help"));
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
        crate::path_tree::Expansion::Expanded,
    );
    app.status.unstaged_tree.select_file(b"new");
    app.diff.key = Some(DiffKey {
        path: "old".into(),
        staged: false,
    });
    app.diff.file = Some(FileDiff::default());
    app.request_selected_diff();
    assert!(app.diff.file.is_none());
    assert_eq!(app.diff.key.as_ref().unwrap().path, "new");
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
    while app.diff.file.is_none() {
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
