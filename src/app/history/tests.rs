use crate::app::App;
use crate::app::chrome::Confirm;
use crate::app::history::graph::{Branches, Crossing, GraphCell, GraphRow, Side};
use crate::app::history::{HistoryAction, PageLoad};
use crate::app::overlay::Foreground;
use crate::app::style::Palette;
use crate::app::tests::{
    TestApp, buffer_text, completed, key, press, reducer, status_reply, unopened_settings,
};
use crate::app::ui::history::{graph::graph_spans, *};
use crate::app::{Effect, Message, RefreshScope, RenderMetrics, RepositoryMessage, View};
use crate::fixture::{git, init_repo, stage_and_commit};
use crate::repository::{Command, Completion, HistoryEntry, HistoryPage};
use crossterm::event::KeyCode;
use ratatui::text::Line;
use ratatui::{Terminal, backend::TestBackend};
use std::time::Instant;

pub(in crate::app) fn entry() -> HistoryEntry {
    HistoryEntry {
        id: "12345678abcdef12345678abcdef12345678abcdef".into(),
        parents: vec![],
        subject: "Readable subject 界 with a longer explanation".into(),
        message: format!(
            "Readable subject\n\n{}",
            (0..50)
                .map(|line| format!("Body line {line} with useful details\n"))
                .collect::<Vec<_>>()
                .concat()
        ),
        author: "Long author name 界".into(),
        email: "author@example.com".into(),
        time: 100,
        time_offset_minutes: 0,
        decorations: vec![
            "feature/a-rather-long-branch-name".into(),
            "origin/main".into(),
        ],
        files: (0..30)
            .map(|index| crate::repository::HistoryFile {
                path: format!("file-{index:02}.rs").into_bytes(),
                status: 'M',
            })
            .collect(),
    }
}

/// History holding only `entry()`, its commit selected.
pub(in crate::app::history) fn app() -> App {
    let mut app = App::new(unopened_settings(), View::History, Instant::now());
    app.history.append_entries([entry()]);
    reducer(&mut app, 0).sync_history_tree();
    app
}

pub(in crate::app::history) fn render(app: &App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    terminal
        .draw(|frame| {
            app.draw_history(
                frame,
                frame.area(),
                &mut crate::app::RenderState::default(),
                0,
                &Palette::for_test(),
            );
        })
        .expect("draw");
    buffer_text(terminal.backend().buffer())
}

#[test]
fn checking_out_a_remote_row_uses_the_existing_local_branch() {
    let temp = tempfile::tempdir().expect("temporary repository");
    let path = temp.path();
    init_repo(path);
    std::fs::write(path.join("file.txt"), "local\n").expect("write fixture");
    stage_and_commit(path, "file.txt", "local");
    let local_tip = git(path, &["rev-parse", "HEAD"]);
    git(path, &["branch", "topic"]);

    std::fs::write(path.join("file.txt"), "remote\n").expect("write newer fixture");
    stage_and_commit(path, "file.txt", "remote");
    git(path, &["remote", "add", "origin", "/unused-remote"]);
    git(path, &["update-ref", "refs/remotes/origin/topic", "HEAD"]);
    git(
        path,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/topic",
        ],
    );
    git(path, &["branch", "--set-upstream-to=origin/topic", "topic"]);

    let mut app = TestApp::new(path.to_path_buf(), View::History);
    app.handle_key(key(KeyCode::Char('b')));
    app.pump_until(|app| {
        app.history
            .branches
            .entries
            .iter()
            .any(|branch| branch.name == "origin/topic")
    });
    app.handle_key(key(KeyCode::Char('/')));
    for character in "origin/topic".chars() {
        app.handle_key(key(KeyCode::Char(character)));
    }
    app.handle_key(key(KeyCode::Enter));
    app.handle_key(key(KeyCode::Enter));
    app.handle_key(key(KeyCode::Char('y')));
    app.pump_until(|app| !app.operations.has_queued_writes() && !app.refresh.status_in_flight);

    assert_eq!(app.chrome.message(), None);
    assert_eq!(
        git(path, &["symbolic-ref", "HEAD"]).trim(),
        "refs/heads/topic"
    );
    assert_eq!(git(path, &["rev-parse", "HEAD"]), local_tip);
    assert_eq!(
        std::fs::read_to_string(path.join("file.txt")).unwrap(),
        "local\n"
    );
    assert!(
        app.history
            .branches
            .entries
            .iter()
            .all(|branch| branch.name != "origin/HEAD"),
        "symbolic remote HEAD is an alias"
    );
}

#[test]
fn branch_checkout_explains_worktree_conflicts() {
    let temp = tempfile::tempdir().expect("temporary repository");
    let path = temp.path().join("repo");
    std::fs::create_dir(&path).expect("create repository directory");
    init_repo(&path);
    std::fs::write(path.join("file.txt"), "base\n").expect("write fixture");
    stage_and_commit(&path, "file.txt", "base");
    git(&path, &["branch", "topic-free"]);
    crate::fixture::git_stdout(
        crate::fixture::git_command(&path)
            .args(["worktree", "add", "-b", "topic-busy"])
            .arg(temp.path().join("other-checkout")),
    );

    let mut app = TestApp::new(path.clone(), View::History);
    app.handle_key(key(KeyCode::Char('b')));
    app.pump_until(|app| app.history.branches.entries.len() == 3);
    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Enter));
    app.pump_until(|app| !app.operations.has_queued_writes() && !app.refresh.status_in_flight);
    assert_eq!(
        app.chrome.message(),
        Some("already checked out in worktree (other-checkout)")
    );
    assert_eq!(git(&path, &["branch", "--show-current"]).trim(), "main");

    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Enter));
    app.pump_until(|app| !app.operations.has_queued_writes() && !app.refresh.status_in_flight);
    assert_eq!(app.chrome.message(), None);
    assert_eq!(app.view, View::History);
    assert_eq!(app.status.head, "topic-free");
    assert_eq!(
        git(&path, &["branch", "--show-current"]).trim(),
        "topic-free"
    );
}

#[test]
fn mixed_reset_replaces_the_index_like_git() {
    let temp = tempfile::tempdir().expect("temporary repository");
    let path = temp.path();
    init_repo(path);
    for content in ["base\n", "next\n"] {
        std::fs::write(path.join("file.txt"), content).expect("write fixture file");
        stage_and_commit(path, "file.txt", content.trim());
    }
    let base = git(path, &["rev-parse", "HEAD^"]).trim().to_owned();
    // Index alone holds "staged"; `git reset --mixed` drops it and keeps worktree.
    std::fs::write(path.join("file.txt"), "staged\n").expect("write staged content");
    git(path, &["add", "file.txt"]);
    std::fs::write(path.join("file.txt"), "worktree\n").expect("write worktree content");

    let mut app = TestApp::new(path.to_path_buf(), View::History);
    app.pump_until(|app| {
        !app.refresh.status_in_flight
            && app.history.page != PageLoad::Loading
            && !app.history.rows().is_empty()
            && !app.history.branches.entries.is_empty()
    });
    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(
        app.history.selected_entry().map(|entry| entry.id.as_str()),
        Some(base.as_str())
    );
    app.handle_key(key(KeyCode::Char('a')));
    let mixed = HistoryAction::ALL
        .iter()
        .position(|action| matches!(action, HistoryAction::MixedReset))
        .expect("mixed reset action");
    for _ in 0..mixed {
        app.handle_key(key(KeyCode::Char('j')));
    }
    app.handle_key(key(KeyCode::Enter));
    let Foreground::Confirm(Confirm::Repository(confirmation)) = &app.foreground else {
        panic!("expected reset confirmation");
    };
    let prompt = &confirmation.prompt;
    assert!(prompt.contains("only staged are lost"), "{prompt}");

    app.handle_key(key(KeyCode::Char('y')));
    app.pump_until(|app| !app.operations.has_queued_writes() && !app.refresh.status_in_flight);
    assert_eq!(app.chrome.message(), None);
    assert_eq!(git(path, &["rev-parse", "HEAD"]).trim(), base);
    assert_eq!(git(path, &["show", ":file.txt"]), "base\n");
    assert_eq!(
        std::fs::read_to_string(path.join("file.txt")).expect("read worktree file"),
        "worktree\n"
    );
}

#[test]
fn modal_drops_the_g_prefix() {
    let mut app = app();
    app.history.append_entries([HistoryEntry {
        id: "second".into(),
        ..entry()
    }]);
    reducer(&mut app, 0).sync_history_tree();
    app.history.selected = 1;
    press(&mut app, KeyCode::Char('g'));
    // Stands in for deferred confirmation opening after `g`.
    app.open_overlay(Foreground::Confirm(Confirm::Quit));
    press(&mut app, KeyCode::Char('n'));
    assert!(matches!(app.foreground, Foreground::None));
    press(&mut app, KeyCode::Char('g'));
    assert_eq!(app.history.selected, 1);
}

#[test]
fn only_history_scope_changes_reload_history() {
    let now = Instant::now();
    let metrics = RenderMetrics::default();
    let mut state = App::new(unopened_settings(), View::History, now);
    let status = |generation| completed(status_reply(generation, Vec::new(), Vec::new()));
    let page = |generation| {
        completed(Completion::History {
            generation,
            cursor: None,
            page: Ok(HistoryPage {
                entries: vec![entry()],
                next: None,
            }),
        })
    };
    let changed = |scope| Message::Repository(RepositoryMessage::Changed(scope));
    let requests_history = |effects: &[Effect]| {
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Repository(Command::History { .. })))
    };
    state.update(Message::Start, now, 3, metrics);
    state.update(status(1), now, 3, metrics);

    // Page in flight survives worktree change and still applies afterwards.
    let mut effects = state
        .update(changed(RefreshScope::Status), now, 3, metrics)
        .effects;
    effects.extend(state.update(status(2), now, 3, metrics).effects);
    assert!(!requests_history(&effects));
    state.update(page(1), now, 3, metrics);
    assert_eq!(state.history.rows().len(), 1);
    assert!(state.history.page == PageLoad::Exhausted);

    let mut effects = state
        .update(changed(RefreshScope::Status), now, 3, metrics)
        .effects;
    effects.extend(state.update(status(3), now, 3, metrics).effects);
    assert!(!requests_history(&effects));

    let effects = state
        .update(changed(RefreshScope::History), now, 3, metrics)
        .effects;
    assert!(requests_history(&effects));
    // Page of superseded History load never applies.
    state.update(page(1), now, 3, metrics);
    assert!(state.history.page == PageLoad::Loading);
}

#[test]
fn refused_history_page_is_retried_when_the_status_refresh_completes() {
    let now = Instant::now();
    let metrics = RenderMetrics::default();
    let mut state = App::new(unopened_settings(), View::History, now);
    let status = |generation| completed(status_reply(generation, Vec::new(), Vec::new()));
    let page = |generation, id: &str| {
        completed(Completion::History {
            generation,
            cursor: None,
            page: Ok(HistoryPage {
                entries: vec![HistoryEntry {
                    id: id.into(),
                    ..entry()
                }],
                next: None,
            }),
        })
    };
    state.update(Message::Start, now, 3, metrics);
    state.update(status(1), now, 3, metrics);
    state.update(page(1, "old"), now, 3, metrics);
    assert_eq!(state.history.generation, Some(1));
    assert!(state.history.page == PageLoad::Exhausted);

    // Watcher's refresh takes last slot, so its History page is refused.
    let changed = state.update(
        Message::Repository(RepositoryMessage::Changed(RefreshScope::History)),
        now,
        1,
        metrics,
    );
    assert!(matches!(
        changed.effects.as_slice(),
        [Effect::Repository(Command::Refresh { generation: 2 })]
    ));
    assert_eq!(state.history.generation, Some(1));

    // Status reply for same generation finds list stale and retries.
    let retried = state.update(status(2), now, 3, metrics);
    assert!(matches!(
        retried.effects.as_slice(),
        [Effect::Repository(Command::History {
            generation: 2,
            cursor: None
        })]
    ));
    assert_eq!(state.history.generation, Some(2));
    assert!(state.history.page == PageLoad::Loading);
    assert_eq!(
        state
            .history
            .rows()
            .first()
            .map(|row| row.entry.id.as_str()),
        Some("old")
    );

    state.update(page(2, "new"), now, 3, metrics);
    assert_eq!(
        state
            .history
            .rows()
            .first()
            .map(|row| row.entry.id.as_str()),
        Some("new")
    );
    assert!(state.history.page == PageLoad::Exhausted);
}

#[test]
fn history_rows_prioritize_subject_and_fit_unicode_at_each_width() {
    let entry = entry();
    let graph = GraphRow {
        cells: vec![
            detached_node(false),
            GraphCell::Horizontal,
            GraphCell::Bend {
                from: Side::Left,
                incoming: false,
                crossing: Crossing::None,
            },
        ],
        lane: 0,
    };
    let palette = Palette::for_test();
    for width in 0..=160usize {
        let row = Line::from(history_row(
            &entry,
            &graph,
            3.min(width.saturating_sub(2)),
            width,
            200,
            false,
            &palette,
        ));
        assert_eq!(row.width(), width, "width {width}");
        let text = row.to_string();
        assert!(!text.contains("12345678"), "{text}");
        assert!(!text.contains("Long author"), "{text}");
        if width >= 78 {
            assert!(text.starts_with("●─╮ Readable subject 界 with a longer explanation"));
            assert!(text.contains(" · 2 refs"), "{text}");
            assert!(text.ends_with("1m"), "{text}");
        }
    }
}

#[test]
fn history_refs_never_shorten_the_subject() {
    let palette = Palette::for_test();
    let graph = GraphRow {
        cells: vec![detached_node(false)],
        lane: 0,
    };
    let mut entry = entry();
    entry.subject = "Tag the new release".into();
    entry.decorations = vec!["main".into(), "origin/main".into()];
    let render = |entry: &HistoryEntry| {
        Line::from(history_row(entry, &graph, 1, 42, 0, false, &palette)).to_string()
    };
    assert!(render(&entry).contains("Tag the new release  · main +1"));

    entry.subject = "Tag the new release after verification".into();
    let row = render(&entry);
    assert_eq!(row.trim_end(), "● Tag the new release after verification");
}

fn detached_node(merge: bool) -> GraphCell {
    GraphCell::Commit {
        merge,
        incoming: false,
        continuing: false,
        branches: Branches::None,
    }
}

#[test]
fn history_graph_overflow_keeps_every_commit_marker() {
    let palette = Palette::for_test();
    for lane in 0..8 {
        let mut cells = vec![GraphCell::Vertical { crossed: false }; 15];
        let merge = lane % 2 == 0;
        *cells.iter_mut().step_by(2).nth(lane).expect("lane cell") = detached_node(merge);
        let row = GraphRow { cells, lane };
        for width in [1, 2, 3, 9] {
            for connected in [false, true] {
                let rendered = Line::from(graph_spans(&row, width, connected, &palette));
                assert_eq!(rendered.width(), width);
                let text = rendered.to_string();
                let detached = if merge { '◆' } else { '●' };
                let node = if merge { '\u{f5ee}' } else { '\u{f5ef}' };
                assert!(text.contains(detached) || connected && text.contains(node));
                if width > 1 {
                    assert!(text.contains('…'));
                }
            }
        }
    }
}

#[test]
fn history_list_shows_the_sidebar_from_100_columns() {
    let app = app();
    for (width, height) in [(80, 24), (99, 24), (100, 24), (160, 48)] {
        let rendered = render(&app, width, height);
        assert!(rendered.contains("Readable subject"));
        assert_eq!(rendered.contains("author@example.com"), width >= 100);
        assert_eq!(rendered.contains("file-00.rs"), width >= 100);
    }
}

#[test]
fn short_history_list_keeps_the_subject_readable() {
    let app = app();
    assert!(render(&app, 80, 3).contains("● Readable subject"));
    render(&app, 3, 2);
}
