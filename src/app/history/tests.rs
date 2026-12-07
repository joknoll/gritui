use crate::app::App;
use crate::app::history::graph::{Branches, Crossing, GraphCell, GraphRow, Side};
use crate::app::history::{HistoryAction, PageLoad};
use crate::app::style::Palette;
use crate::app::tests::TestApp;
use crate::app::tests::unopened_settings;
use crate::app::ui::history::{graph::graph_spans, *};
use crate::app::{Effect, Message, RefreshScope, RenderMetrics, RepositoryMessage, View};
use crate::fixture::{git, init_repo, stage_and_commit};
use crate::repository::{Command, Completion, HistoryEntry, HistoryPage, RevertStatus};
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;
use ratatui::text::Line;
use ratatui::{Terminal, backend::TestBackend};
use std::time::{Duration, Instant};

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

pub(in crate::app::history) fn app() -> (tempfile::TempDir, TestApp) {
    let temp = tempfile::tempdir().expect("temporary repository");
    init_repo(temp.path());
    let mut app = TestApp::new(temp.path().to_owned(), View::Status, 30, None, None);
    app.view = View::History;
    app.history.append_entries([entry()]);
    app.reduce(crate::app::update::Reducer::sync_history_tree);
    (temp, app)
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
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect()
}

pub(in crate::app::history) fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// Applies worker replies until `done` holds.
fn complete_until(app: &mut TestApp, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(10))
        .expect("repository completion deadline");
    while !done(app) {
        let completion = app
            .runtime
            .repository
            .completions
            .recv_deadline(deadline)
            .expect("repository completion");
        app.complete(completion);
    }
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

    let mut app = TestApp::new(path.to_path_buf(), View::History, 30, None, None);
    app.handle_key(key(KeyCode::Char('b')));
    complete_until(&mut app, |app| {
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
    complete_until(&mut app, |app| {
        !app.operations.has_queued_writes() && !app.refresh.status_in_flight
    });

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
fn branch_checkout_is_available_from_history_and_explains_worktree_conflicts() {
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

    let mut app = TestApp::new(path.clone(), View::Status, 30, None, None);
    assert!(!app.handle_key(key(KeyCode::Char('b'))));
    app.handle_key(key(KeyCode::Char('2')));
    app.handle_key(key(KeyCode::Char('b')));
    complete_until(&mut app, |app| app.history.branches.entries.len() == 3);
    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Enter));
    complete_until(&mut app, |app| {
        !app.operations.has_queued_writes() && !app.refresh.status_in_flight
    });
    assert_eq!(
        app.chrome.message(),
        Some("Already checked out in worktree other-checkout")
    );
    assert_eq!(git(&path, &["branch", "--show-current"]).trim(), "main");

    app.handle_key(key(KeyCode::Down));
    app.handle_key(key(KeyCode::Enter));
    complete_until(&mut app, |app| {
        !app.operations.has_queued_writes() && !app.refresh.status_in_flight
    });
    assert_eq!(app.chrome.message(), None);
    assert_eq!(app.view, View::History);
    assert_eq!(app.status.head, "topic-free");
    assert_eq!(
        git(&path, &["branch", "--show-current"]).trim(),
        "topic-free"
    );
}

#[test]
fn mixed_reset_warns_that_the_index_is_replaced_and_matches_git() {
    let temp = tempfile::tempdir().expect("temporary repository");
    let path = temp.path();
    init_repo(path);
    for content in ["base\n", "next\n"] {
        std::fs::write(path.join("file.txt"), content).expect("write fixture file");
        stage_and_commit(path, "file.txt", content.trim());
    }
    let base = git(path, &["rev-parse", "HEAD^"]).trim().to_owned();
    // The index alone holds "staged"; `git reset --mixed` drops it and keeps the worktree.
    std::fs::write(path.join("file.txt"), "staged\n").expect("write staged content");
    git(path, &["add", "file.txt"]);
    std::fs::write(path.join("file.txt"), "worktree\n").expect("write worktree content");

    let mut app = TestApp::new(path.to_path_buf(), View::History, 30, None, None);
    complete_until(&mut app, |app| {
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
    assert!(
        matches!(
            app.foreground,
            crate::app::overlay::Foreground::Menu(crate::app::overlay::Menu {
                purpose: crate::app::overlay::MenuPurpose::HistoryActions,
                selected: 0,
            })
        ),
        "action menu"
    );
    let mixed = HistoryAction::ALL
        .iter()
        .position(|action| matches!(action, HistoryAction::MixedReset))
        .expect("mixed reset action");
    for _ in 0..mixed {
        app.handle_key(key(KeyCode::Char('j')));
    }
    app.handle_key(key(KeyCode::Enter));
    let crate::app::overlay::Foreground::Confirm(crate::app::chrome::Confirm::Repository(
        confirmation,
    )) = &app.foreground
    else {
        panic!("expected reset confirmation");
    };
    let prompt = &confirmation.prompt;
    assert!(prompt.contains("the index"), "{prompt}");
    assert!(prompt.contains("only staged are lost"), "{prompt}");
    assert!(
        prompt.contains("Working-tree files stay unchanged"),
        "{prompt}"
    );

    app.handle_key(key(KeyCode::Char('y')));
    complete_until(&mut app, |app| {
        !app.operations.has_queued_writes() && !app.refresh.status_in_flight
    });
    assert_eq!(app.chrome.message(), None);
    assert_eq!(git(path, &["rev-parse", "HEAD"]).trim(), base);
    assert_eq!(git(path, &["show", ":file.txt"]), "base\n");
    assert_eq!(
        std::fs::read_to_string(path.join("file.txt")).expect("read worktree file"),
        "worktree\n"
    );
}

#[test]
fn refused_history_page_is_retried_when_the_status_refresh_completes() {
    let now = Instant::now();
    let metrics = RenderMetrics::default();
    let mut state = App::new(unopened_settings(), View::History, now);
    let completed = |completion| Message::Repository(RepositoryMessage::Completed(completion));
    let status = |generation| {
        completed(Completion::Status {
            head: "main".into(),
            tracking: String::new(),
            generation,
            unstaged: Vec::new(),
            staged: Vec::new(),
            revert: RevertStatus::None,
        })
    };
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

    // The watcher's refresh takes the last slot, so its History page is refused.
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

    // The Status reply for the same generation finds the list stale and retries.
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
fn history_list_restores_right_sidebar_and_keeps_narrow_layout_readable() {
    let (_temp, mut app) = app();
    let mut narrow = entry();
    narrow.id = "root".into();
    app.history.append_entries([narrow]);
    app.history
        .append_entries((0..100).map(|index| HistoryEntry {
            id: format!("merge-{index}"),
            parents: vec![format!("left-{index}"), format!("right-{index}")],
            ..entry()
        }));
    let palette = Palette::for_test();
    for (width, height) in [(80, 24), (120, 32), (160, 48), (3, 2)] {
        let rendered = render(&app, width, height);
        if width >= 80 {
            assert!(rendered.contains("Readable subject"));
            assert_eq!(rendered.contains("author@example.com"), width >= 100);
            assert_eq!(rendered.contains("Files 30"), width >= 100);
        }
        if width >= 100 {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    app.draw_history(
                        frame,
                        frame.area(),
                        &mut crate::app::RenderState::default(),
                        0,
                        &palette,
                    );
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let sidebar_x = width * 60 / 100;
            let right = (0..height)
                .map(|y| {
                    (sidebar_x..width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert!(right.contains("author@example.com"));
            assert!(right.contains("file-00.rs"));
            assert_eq!(buffer[(0, 0)].symbol(), "›");
            assert_eq!(buffer[(0, 0)].fg, palette.accent);
            let [list, _] = ratatui::layout::Layout::horizontal([
                ratatui::layout::Constraint::Percentage(60),
                ratatui::layout::Constraint::Percentage(40),
            ])
            .spacing(3)
            .areas(ratatui::layout::Rect::new(0, 0, width, height));
            let rule = list.right() + 1;
            for y in [1, height / 2 + 1] {
                assert_eq!(buffer[(rule, y)].symbol(), "│");
                assert_eq!(buffer[(rule, y)].fg, palette.faint);
            }
        }
    }
    let rendered = render(&app, 80, 3);
    assert!(rendered.contains("● Readable subject"));
}

mod graph {
    use crate::app::history::graph::*;

    fn graph(commits: &[(&str, &[&str])]) -> Vec<GraphRow> {
        let parents = commits
            .iter()
            .map(|(_, parents)| {
                parents
                    .iter()
                    .map(|id| (*id).to_owned())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        Graph::default().append(
            commits
                .iter()
                .zip(&parents)
                .map(|((id, _), parents)| GraphCommit { id, parents }),
        )
    }

    #[test]
    fn history_pages_preserve_lanes_at_every_boundary() {
        let parents = [
            vec!["a".into(), "b".into()],
            vec!["r".into()],
            vec!["r".into()],
            vec![],
            vec![],
        ];
        let commits = ["m", "a", "b", "r", "disconnected"]
            .iter()
            .zip(&parents)
            .map(|(id, parents)| GraphCommit { id, parents })
            .collect::<Vec<_>>();
        let expected = Graph::default().append(commits.clone());
        for boundary in 0..=commits.len() {
            let mut graph = Graph::default();
            let (before, after) = commits.split_at_checked(boundary).expect("page boundary");
            let mut rows = graph.append(before.iter().copied());
            let first_page = rows.clone();
            rows.extend(graph.append(after.iter().copied()));
            assert_eq!(rows, expected);
            assert_eq!(rows.get(..boundary), Some(first_page.as_slice()));
        }
        let mut graph = Graph::default();
        let rows = commits
            .into_iter()
            .flat_map(|commit| graph.append([commit]))
            .collect::<Vec<_>>();
        assert_eq!(rows, expected);
    }

    #[test]
    fn linear_history_stays_in_one_lane() {
        let rows = graph(&[("c", &["b"]), ("b", &["a"]), ("a", &[])]);
        assert_eq!(
            rows.iter().map(|row| row.lane).collect::<Vec<_>>(),
            [0, 0, 0]
        );
        assert!(rows.iter().all(|row| row.text().starts_with('●')));
    }

    #[test]
    fn branch_and_merge_use_stable_adjacent_lanes() {
        let rows = graph(&[("m", &["a", "b"]), ("a", &["r"]), ("b", &["r"]), ("r", &[])]);
        assert_eq!(
            rows.iter().map(|row| row.lane).collect::<Vec<_>>(),
            [0, 0, 1, 0]
        );
        assert!(rows.first().expect("merge row").text().starts_with("◆─╮"));
    }

    #[test]
    fn disconnected_tips_are_deterministic() {
        let rows = graph(&[("a", &[]), ("x", &[])]);
        assert_eq!(rows.iter().map(|row| row.lane).collect::<Vec<_>>(), [0, 0]);
    }

    #[test]
    fn connections_preserve_crossed_active_lanes() {
        let rows = graph(&[
            ("merge", &["a", "b"]),
            ("other", &["c"]),
            ("a", &["c"]),
            ("b", &["root"]),
            ("c", &["root"]),
            ("root", &[]),
        ]);
        let crossing = rows.get(2).expect("crossing row");
        assert_eq!(crossing.text(), "●─┼─╮");
        assert_eq!(
            crossing.cells.get(2),
            Some(&GraphCell::Vertical { crossed: true })
        );
        assert_eq!(rows.get(3).map(|row| row.lane), Some(1));
    }

    #[test]
    fn crossing_rows_keep_their_shape_across_page_boundaries() {
        let parents = [
            vec!["a".into(), "b".into()],
            vec!["c".into()],
            vec!["c".into()],
            vec![],
            vec![],
        ];
        let commits = ["merge", "other", "a", "b", "c"]
            .iter()
            .zip(&parents)
            .map(|(id, parents)| GraphCommit { id, parents })
            .collect::<Vec<_>>();
        let expected = Graph::default().append(commits.clone());
        for boundary in 0..=commits.len() {
            let mut graph = Graph::default();
            let (before, after) = commits.split_at_checked(boundary).expect("page boundary");
            let mut rows = graph.append(before.iter().copied());
            rows.extend(graph.append(after.iter().copied()));
            assert_eq!(rows, expected);
        }
    }
}
