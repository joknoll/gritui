use crate::app::{
    RenderMetrics, RenderState, View,
    chrome::Pager,
    input::Modal,
    operations::{
        CommitDraft, CommitEditor, ConfirmAction, Confirmation, OperationPhase, OperationState,
    },
    state::PagerBounds,
    style::Palette,
    tests::{TestApp, loaded_status_diff, reducer, unopened_settings},
    update::Reducer,
};
use crate::fixture::{git, init_repo, stage_and_commit};
use crate::repository::{CommitKind, Completion, FileDiff, MutationOutcome, OperationKind};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Terminal,
    backend::TestBackend,
    buffer::{Buffer, Cell},
    style::{Color, Modifier},
    text::Line,
};
use std::time::{Duration, Instant};

#[test]
fn chrome_hides_unfinished_view_and_path_at_supported_sizes() {
    let (_temp, app) = super::super::tests::history_app(0);
    for (width, height) in [(80, 24), (120, 32), (160, 48), (5, 3), (1, 1)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| app.draw_test(frame, &mut RenderState::default()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(Cell::symbol).collect();
        assert!(!text.contains("Worktrees"));
        assert!(!text.contains(&app.settings.root.display().to_string()));
        if width >= 80 {
            assert!(text.contains("Status   History   Files"));
            assert!(text.contains("? all keys"));
        }
    }
}

#[test]
fn active_tab_uses_terminal_foreground_and_underline() {
    let palette = Palette::for_test();
    for active in View::ALL {
        let mut app = crate::app::App::new(unopened_settings(), active, Instant::now());
        app.status.head = "fixture-branch".into();
        let mut terminal = Terminal::new(TestBackend::new(80, 1)).unwrap();
        terminal
            .draw(|frame| app.draw_header(frame, frame.area(), &palette))
            .unwrap();
        let mut words = terminal
            .backend()
            .buffer()
            .content()
            .split(|cell| cell.symbol() == " ")
            .filter(|cells| !cells.is_empty());
        for tab in View::ALL {
            let cells = words.next().expect("tab label");
            assert_eq!(
                cells.iter().map(Cell::symbol).collect::<String>(),
                tab.title()
            );
            let (foreground, modifier) = if tab == active {
                (Color::Reset, Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                (palette.muted, Modifier::empty())
            };
            assert!(
                cells
                    .iter()
                    .all(|cell| cell.fg == foreground && cell.modifier == modifier)
            );
        }
        let branch = words.next_back().expect("branch label");
        assert_eq!(
            branch.iter().map(Cell::symbol).collect::<String>(),
            "fixture-branch"
        );
        assert!(branch.iter().all(|cell| cell.fg == palette.accent));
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
    assert!(matches!(
        app.foreground,
        crate::app::input::Foreground::Pager(Pager::Help(_))
    ));
    app.handle(Event::Key(KeyEvent::new(
        KeyCode::Char('2'),
        KeyModifiers::NONE,
    )));
    assert_eq!(app.view, View::Status);
    app.handle(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
    assert!(matches!(
        app.foreground,
        crate::app::input::Foreground::None
    ));
    assert!(!app.quit);
}

#[test]
fn pasted_commands_are_never_executed_and_messages_remain_multiline() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    app.handle(Event::Paste("q\n2\nf".into()));
    assert!(!app.quit);
    assert_eq!(app.view, View::Status);
    app.operations.commit_draft = CommitDraft::Open(CommitEditor {
        kind: CommitKind::Normal,
        message: String::new(),
    });
    app.handle(Event::Paste("subject\r\n\r\nbody\u{1b}".into()));
    assert_eq!(
        app.operations.commit_draft.editor().unwrap().message,
        "subject\n\nbody"
    );
    assert!(!app.operations.changing());
}

#[test]
fn running_commit_allows_browsing_and_restores_failed_message() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    app.operations.commit_draft = CommitDraft::Open(CommitEditor {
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
    assert!(app.operations.commit_draft.open_editor().is_none());
    app.handle(Event::Paste("must not edit a running commit".into()));
    app.handle(Event::Key(KeyEvent::new(
        KeyCode::Char('q'),
        KeyModifiers::NONE,
    )));
    assert!(!app.quit);
    assert_eq!(
        app.operations.commit_draft.editor().unwrap().message,
        "keep this message"
    );
    app.complete(Completion::OperationFinished {
        kind: OperationKind::Commit,
        result: Err(rootcause::Report::new(
            crate::repository::RepositoryError::Operation("hook rejected commit"),
        )),
    });
    assert!(app.operations.commit_draft.open_editor().is_some());
    assert_eq!(
        app.operations.commit_draft.editor().unwrap().message,
        "keep this message"
    );
    app.operations.current.as_mut().unwrap().phase = OperationPhase::Running(OperationKind::Commit);
    app.operations.commit_draft.hide();
    app.complete(Completion::OperationFinished {
        kind: OperationKind::Commit,
        result: Ok(()),
    });
    assert!(!app.operations.commit_draft.exists());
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
    app.operations.commit_draft = CommitDraft::Open(CommitEditor {
        kind: CommitKind::Normal,
        message: "initial commit draft".into(),
    });
    app.reduce(|reducer| {
        assert!(reducer.prepare_commit(true));
        reducer.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
    });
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
    assert!(app.operations.commit_draft.open_editor().is_some());
    assert_eq!(
        app.operations.commit_draft.editor().unwrap().message,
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
    app.operations.commit_draft = CommitDraft::Open(CommitEditor {
        kind: CommitKind::Normal,
        message: "preserved message".into(),
    });
    app.operations.commit_draft.hide();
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
    app.foreground =
        crate::app::input::Foreground::HistoryActions(crate::app::history::HistoryAction::Reword);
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
    assert!(!reducer(&mut app, 0).handle_paste("unexpected paste"));
    assert_eq!(
        app.operations.commit_draft.editor().unwrap().message,
        "preserved message"
    );
}

#[test]
fn help_scroll_recovers_after_resize_and_editor_hints_match_bindings() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    app.foreground = crate::app::input::Foreground::Pager(Pager::Help(50));
    let metrics = RenderMetrics {
        help: Some(PagerBounds {
            maximum: 5,
            page_height: 1,
        }),
        ..RenderMetrics::default()
    };
    Reducer::new(&mut app, Instant::now(), 0, metrics)
        .handle_pager_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    assert!(matches!(
        app.foreground,
        crate::app::input::Foreground::Pager(Pager::Help(4))
    ));
    app.foreground = crate::app::input::Foreground::None;
    app.operations.commit_draft = CommitDraft::Open(CommitEditor {
        kind: CommitKind::Normal,
        message: String::new(),
    });
    let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
    terminal
        .draw(|frame| app.draw_footer(frame, frame.area(), &Palette::for_test()))
        .unwrap();
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(Cell::symbol)
        .collect();
    assert!(text.contains("ctrl-s commit"));
    assert!(!text.contains("? all keys"));
}

#[test]
fn help_preserves_the_hanging_indent_when_the_terminal_is_narrow() {
    let (_temp, app) = super::super::tests::history_app(0);
    let sizes: [(u16, &[&str], u16); 2] = [
        (80, &["    enter              stage"], 4),
        (20, &["    enter"], 4),
    ];
    let palette = Palette::for_test();
    for (width, expected, key_x) in sizes {
        let mut terminal = Terminal::new(TestBackend::new(width, 10)).unwrap();
        terminal
            .draw(|frame| app.draw_help(frame, &mut RenderState::default(), 0, &palette))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rows = screen_rows(buffer);
        assert!(
            rows.windows(expected.len()).any(|rows| rows == expected),
            "{rows:?}"
        );
        let key = buffer
            .cell((key_x, 3))
            .expect("the first Help key is on screen");
        assert_eq!(key.symbol(), "e");
        assert_eq!(key.fg, palette.accent);
    }
}

#[test]
fn narrow_history_footer_keeps_the_original_hint_budget() {
    let app = crate::app::App::new(unopened_settings(), View::History, Instant::now());
    let mut terminal = Terminal::new(TestBackend::new(30, 4)).unwrap();
    terminal
        .draw(|frame| app.draw_test(frame, &mut RenderState::default()))
        .unwrap();
    assert_eq!(
        screen_rows(terminal.backend().buffer())
            .last()
            .map(String::as_str),
        Some(" / search · ? all keys"),
    );
}

#[test]
fn pager_clamps_scroll_and_fills_the_rule_by_display_width() {
    let palette = Palette::for_test();
    for (width, height, maximum) in [(1, 1, 2), (20, 4, 2)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut bounds = None;
        terminal
            .draw(|frame| {
                bounds = Some(crate::app::ui::chrome::draw_pager(
                    frame,
                    frame.area(),
                    "log",
                    ["first", "second", "last"].map(Line::raw).into(),
                    u16::MAX,
                    &palette,
                ));
            })
            .unwrap();
        assert_eq!(
            bounds,
            Some(PagerBounds {
                maximum,
                page_height: 1
            })
        );
        if width == 20 {
            let rows = screen_rows(terminal.backend().buffer());
            assert_eq!(rows.get(1).map(String::as_str), Some("last"));
            assert_eq!(
                rows.get(2).map(String::as_str),
                Some("───────────── 100% ─")
            );
        }
    }
}

#[test]
fn opening_log_and_scrolling_in_one_batch_uses_previous_log_bounds() {
    use crate::app::{Input, Message, input::Foreground};

    let now = Instant::now();
    let mut app = crate::app::App::new(unopened_settings(), View::Status, now);
    app.operations.current = Some(OperationState {
        phase: OperationPhase::Running(OperationKind::Fetch),
        started: now,
        output: b"remote output\n".repeat(150),
        ansi_escape: false,
    });
    let mut terminal = Terminal::new(TestBackend::new(100, 100)).unwrap();
    let mut render = RenderState::default();
    let press = |app: &mut crate::app::App, code, metrics| {
        app.update(
            Message::Input(Input::Key(KeyEvent::new(code, KeyModifiers::NONE))),
            now,
            0,
            metrics,
        );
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
    reducer(&mut app, 1).request_selected_diff();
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
    assert!(reducer(&mut app, 1).enter_diff(false));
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
        if let Completion::Mutation { result, .. } = completion {
            let outcome = result.expect("staging the selected hunk should succeed");
            assert!(matches!(outcome, MutationOutcome::Applied), "{outcome:?}");
            break;
        }
        app.complete(completion);
    }
    assert_eq!(git(temp.path(), &["show", ":file.txt"]), "after\n");
}

#[test]
fn activity_line_reports_running_finished_and_failed_work() {
    let (_temp, mut app) = super::super::tests::history_app(0);
    let started = Instant::now();
    app.operations.current = Some(OperationState {
        phase: OperationPhase::Running(OperationKind::Push),
        started,
        output: Vec::new(),
        ansi_escape: false,
    });
    let now = started.checked_add(Duration::from_secs(3)).unwrap();
    let palette = Palette::for_test();
    let line = |app: &crate::app::App| {
        let mut terminal = Terminal::new(TestBackend::new(80, 1)).unwrap();
        terminal
            .draw(|frame| app.draw_activity(frame, frame.area(), now, &palette))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(Cell::symbol)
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
            .draw(|frame| app.draw_test(frame, &mut RenderState::default()))
            .unwrap();
        screen_rows(terminal.backend().buffer())
    };
    app.show_confirmation(Confirmation {
        title: "Confirm push",
        prompt: "Push using this repository's configured remote and refspecs?".into(),
        action: ConfirmAction::ApprovePush,
    });
    let rows = screen(&app);
    // The sheet ends with a blank row right above the activity line.
    let row = |index| rows.get(index).expect("the confirmation row is on screen");
    assert_eq!(row(16), "  Confirm push");
    assert_eq!(
        row(17),
        "  Push using this repository's configured remote and refspecs?"
    );
    assert_eq!(row(19), "  › 1. Yes  (y)");
    assert_eq!(row(20), "    2. No  (n)");
    assert_eq!(row(21), "");
    app.foreground = crate::app::input::Foreground::None;
    app.operations.commit_draft = CommitDraft::Open(CommitEditor {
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
    assert!(
        rows.get(23)
            .expect("the footer is on screen")
            .ends_with("subject 53 / 50")
    );
}

fn screen_rows(buffer: &Buffer) -> Vec<String> {
    let width = usize::from(buffer.area.width);
    assert!(width > 0, "the test screen has at least one column");
    buffer
        .content()
        .chunks_exact(width)
        .map(|row| {
            row.iter()
                .map(Cell::symbol)
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}
