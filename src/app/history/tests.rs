use crate::app::App;
use crate::app::View;
use crate::app::history::graph::GraphRow;
use crate::app::history::view::*;
use crate::app::tests::TestApp;
use crate::repository::HistoryEntry;
use crate::repository::tests::init_repo;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;
use ratatui::style::Color;
use ratatui::text::Line;
use ratatui::{Terminal, backend::TestBackend};

pub(in crate::app::history) fn entry() -> HistoryEntry {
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
    app.history.entries = vec![entry()];
    app.history.graph = vec![GraphRow {
        cells: vec!['●'],
        lane: 0,
    }];
    app.sync_history_tree();
    (temp, app)
}

pub(in crate::app::history) fn render(app: &App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    terminal
        .draw(|frame| {
            app.draw_history(frame, frame.area(), &mut crate::app::RenderState::default());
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

#[test]
fn history_rows_prioritize_subject_and_fit_unicode_at_each_width() {
    let entry = entry();
    let graph = GraphRow {
        cells: vec!['●', '─', '╮'],
        lane: 0,
    };
    for width in [1usize, 2, 10, 38, 58, 78, 118, 158] {
        let row = history_row(
            &entry,
            Some(&graph),
            3.min(width.saturating_sub(2)),
            width,
            200,
            true,
        );
        assert_eq!(row.width(), width, "width {width}");
        let text = row.to_string();
        if width >= 78 {
            assert!(text.starts_with("●─╮ Readable subject"));
            assert!(text.contains("12345678"));
            assert!(text.contains('…'));
        }
        if width == 78 {
            assert!(!text.contains("Long author"));
        }
        if width >= 118 {
            assert!(text.contains("Long author"));
        }
    }
}

#[test]
fn history_graph_overflow_keeps_every_commit_marker() {
    for lane in 0..8 {
        let mut cells = vec!['│'; 15];
        cells[lane * 2] = if lane % 2 == 0 { '◆' } else { '●' };
        let row = GraphRow { cells, lane };
        for width in [1, 2, 3, 9] {
            let rendered = Line::from(graph_spans(Some(&row), width));
            assert_eq!(rendered.width(), width);
            let text = rendered.to_string();
            assert!(text.contains(if lane % 2 == 0 { '◆' } else { '●' }));
            if width > 1 {
                assert!(text.contains('…'));
            }
        }
    }
}

#[test]
fn history_list_restores_right_sidebar_and_keeps_narrow_layout_readable() {
    let (_temp, mut app) = app();
    app.history.graph.extend((0..100).map(|_| GraphRow {
        cells: vec!['│'; 99],
        lane: 0,
    }));
    for (width, height) in [(80, 24), (120, 32), (160, 48), (3, 2)] {
        let rendered = render(&app, width, height);
        if width >= 80 {
            assert!(rendered.contains("Readable subject"));
            assert_eq!(rendered.contains("Author:"), width >= 100);
            assert_eq!(rendered.contains("Files · 30"), width >= 100);
        }
        if width >= 100 {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    app.draw_history(frame, frame.area(), &mut crate::app::RenderState::default());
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
            assert!(right.contains("Author:"));
            assert!(right.contains("file-00.rs"));
            assert_eq!(buffer[(0, 1)].fg, Color::Cyan);
            assert_eq!(buffer[(sidebar_x, 1)].fg, Color::DarkGray);
            assert_eq!(buffer[(sidebar_x, height / 2 + 1)].fg, Color::DarkGray);
        }
    }
    app.history.graph = vec![GraphRow {
        cells: vec!['●'],
        lane: 0,
    }];
    app.history.graph.extend((0..100).map(|_| GraphRow {
        cells: vec!['│'; 99],
        lane: 0,
    }));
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
            let mut rows = graph.append(commits[..boundary].iter().copied());
            let first_page = rows.clone();
            rows.extend(graph.append(commits[boundary..].iter().copied()));
            assert_eq!(rows, expected);
            assert_eq!(&rows[..boundary], first_page.as_slice());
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
        assert!(rows[0].text().starts_with("◆─╮"));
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
        assert_eq!(rows[2].text(), "●─┼─╮");
        assert_eq!(rows[2].cells[2], '┼');
        assert_eq!(rows[3].lane, 1);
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
            let mut rows = graph.append(commits[..boundary].iter().copied());
            rows.extend(graph.append(commits[boundary..].iter().copied()));
            assert_eq!(rows, expected);
        }
    }
}
