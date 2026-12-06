use crate::app::files::view::*;
use crate::app::review::{ReviewPath, Target};
use crate::app::tests::TestApp;
use crate::app::widgets;
use crate::app::{View, review};
use crate::fixture::init_repo;
use crate::paths::RowKind;
use crate::repository::DiffLinePosition;
use crate::repository::DiffLineType;
use crate::repository::FileDiff;
use crate::repository::files::Content;
use crate::repository::files::Mode;
use crate::repository::files::{FileLoad as FilesCompletion, Request, Source};
use crate::repository::{DiffLine, Hunk};
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;
use ratatui::style::Color;

#[test]
fn tracked_tree_starts_collapsed_and_supports_top_and_end() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let mut app = TestApp::new(dir.path().to_owned(), View::Files, 30, None, None);
    let request = app.files.request.clone();
    app.complete_files(FilesCompletion::Loaded {
        request,
        paths: vec!["a/nested/file".into(), "a/root".into(), "z/file".into()],
        path: Some("a/nested/file".into()),
        content: Content::Unavailable("test".into()),
    });
    assert!(
        app.files
            .tree
            .rows(0, 100)
            .all(|row| matches!(row.kind, RowKind::Directory { collapsed: true }))
    );
    assert_eq!(app.files.tree.rows(0, 100).count(), 2);
    let key = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE);
    app.handle_files_key(key('G'));
    assert_eq!(app.files.tree.selection().0, 1);
    app.handle_files_key(key('g'));
    assert_eq!(app.files.tree.selection().0, 1);
    app.handle_files_key(key('g'));
    assert_eq!(app.files.tree.selection().0, 0);
    app.handle_files_key(key('l'));
    assert!(
        app.files.tree.rows(0, 100).any(|row| row.label == b"nested"
            && matches!(row.kind, RowKind::Directory { collapsed: true }))
    );
}

#[test]
fn refresh_loads_the_leaf_at_the_previous_visual_position() {
    let dir = tempfile::tempdir().expect("fixture directory");
    init_repo(dir.path());
    let mut app = TestApp::new(dir.path().to_owned(), View::Files, 30, None, None);
    app.files.tree.replace(
        [b"a", b"b", b"c", b"d"].map(|path| (path.to_vec(), ())),
        crate::paths::Expansion::Collapsed,
    );
    app.files.tree.select_file(b"c");
    let request = app.files.reload();
    assert!(app.complete_files(FilesCompletion::Loaded {
        request,
        paths: vec![b"a".to_vec(), b"b".to_vec(), b"d".to_vec()],
        path: Some(b"a".to_vec()),
        content: Content::Unavailable("fallback file".into()),
    }));
    assert_eq!(app.files.tree.selection(), (2, 3));
    assert_eq!(app.files.request.path.as_deref(), Some(b"d".as_slice()));
    assert!(app.files.path.is_none());
}

#[test]
fn line_notes_work_in_every_diff_view() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let mut app = TestApp::new(dir.path().to_owned(), View::Status, 30, None, None);
    let diff = FileDiff {
        hunks: vec![Hunk {
            header_hash: 42,
            lines: vec![
                DiffLine {
                    line_type: DiffLineType::Header,
                    content: "@@ -1 +1 @@".into(),
                    ..Default::default()
                },
                DiffLine {
                    line_type: DiffLineType::Add,
                    content: "new".into(),
                    position: DiffLinePosition {
                        old_lineno: None,
                        new_lineno: Some(1),
                    },
                },
            ],
        }],
        lines: 2,
        ..Default::default()
    };
    let status = crate::app::tests::loaded_status_diff("a", diff.clone());
    let history = DiffPreview::loaded(
        DiffTarget::Commit {
            revision: 0,
            id: "a".repeat(40),
            path: "a".into(),
        },
        diff.clone(),
    );
    for (view, preview) in [(View::Status, status), (View::History, history)] {
        app.view = view;
        app.diff.open(preview);
        app.diff.selected = 1;
        assert!(app.open_note());
        assert!(matches!(
            app.notes.editor.take().unwrap().target,
            Target::Lines {
                start: 1,
                end: 1,
                ..
            }
        ));
    }
    app.view = View::Files;
    app.files.request.mode = Mode::History;
    app.files.source_focus = true;
    app.files.selected = 1;
    app.files.path = Some("a".into());
    app.files.content = Content::History(vec![crate::repository::files::FileCommit {
        id: "a".repeat(40),
        author: "A".into(),
        subject: "subject".into(),
    }]);
    app.files.history_diff = Some(diff);
    app.handle_files_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
    let editor = app.notes.editor.as_mut().unwrap();
    assert!(
        matches!(&editor.target, Target::Lines { path: ReviewPath::Commit { id, path }, start: 1, .. } if id == &"a".repeat(40) && path == "a")
    );
    editor.text = "line feedback".into();
    app.handle_note_editor_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_ne!(app.matching_note_ids().len(), 0);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
    terminal
        .draw(|frame| {
            app.draw_source_view(frame, frame.area());
        })
        .unwrap();
    let text = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect::<String>();
    assert!(text.contains("Comment on line 1"));
    assert!(text.contains("line feedback"));
}

#[test]
fn copy_exports_directly_and_preserves_dirty_notes_on_failure() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let command = dir.path().join("clipboard");
    std::fs::write(&command, "#!/bin/sh\ncat > \"$0.output\"\n").unwrap();
    std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut app = TestApp::new(
        dir.path().to_owned(),
        View::Files,
        30,
        None,
        Some(command.to_string_lossy().into_owned()),
    );
    app.review.add(
        "feedback".into(),
        Target::File {
            path: ReviewPath::Status("a".into()),
        },
        None,
    );
    app.handle_files_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    app.complete_clipboard();
    assert!(!app.review.dirty());
    assert_eq!(
        std::fs::read_to_string(command.with_extension("output")).unwrap(),
        review::markdown(app.review.draft()).unwrap()
    );
    app.review.add(
        "more".into(),
        Target::File {
            path: ReviewPath::Status("b".into()),
        },
        None,
    );
    app.settings.clipboard = "/bin/false".into();
    app.copy_review();
    assert!(app.review.dirty());
    assert!(app.chrome.message.as_deref().unwrap().contains("clipboard"));
}

#[test]
fn source_range_notes_mark_every_line_and_render_multiline_text() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let mut app = TestApp::new(dir.path().to_owned(), View::Files, 30, None, None);
    app.files.path = Some("a".into());
    app.files.content = Content::Source(Source {
        lines: vec!["one".into(), "two".into(), "three".into()],
        text: "one\ntwo\nthree".into(),
        snapshot: 1,
    });
    app.review.add(
        "first comment line\nsecond comment line".into(),
        Target::Source {
            path: "a".into(),
            range: Some((1, 2)),
        },
        None,
    );
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
    terminal
        .draw(|frame| {
            app.draw_source_view(frame, frame.area());
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    assert_eq!(buffer[(39, 1)].symbol(), "│");
    assert_eq!(buffer[(39, 2)].symbol(), "│");
    assert_eq!(buffer[(39, 1)].fg, crate::app::style::palette().comment);
    let text = buffer
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect::<String>();
    assert!(text.contains("Comment on lines 1–2"));
    assert!(text.contains("second comment line"));
}

#[test]
fn stale_source_and_highlight_cannot_replace_selection() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let mut app = TestApp::new(dir.path().to_owned(), View::Status, 30, None, None);
    app.files.request = Request {
        revision: 2,
        path: Some("new".into()),
        mode: Mode::Source,
    };
    let stale = Request {
        revision: 1,
        path: Some("old".into()),
        mode: Mode::Source,
    };
    assert!(!app.complete_files(FilesCompletion::Loaded {
        request: stale.clone(),
        paths: vec![],
        path: Some("old".into()),
        content: Content::Source(Source {
            lines: vec!["old".into()],
            text: "old".into(),
            snapshot: 1
        })
    }));
    assert!(!app.apply_syntax(crate::app::Highlighted {
        target: crate::app::SyntaxTarget::Source {
            request: stale,
            path: "old".into(),
            snapshot: 1,
        },
        syntax: vec![]
    }));
    assert_eq!(app.files.path, None);
}

#[test]
fn file_history_navigation_rejects_obsolete_diffs_and_returns_to_tree() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let mut app = TestApp::new(dir.path().to_owned(), View::Files, 30, None, None);
    app.files.request.mode = Mode::History;
    app.files.path = Some("a".into());
    app.files
        .tree
        .replace([(b"a".to_vec(), ())], crate::paths::Expansion::Collapsed);
    app.files.tree.select_file(b"a");
    app.files.content = Content::History(vec![
        crate::repository::files::FileCommit {
            id: "a".repeat(40),
            author: "A".into(),
            subject: "new".into(),
        },
        crate::repository::files::FileCommit {
            id: "b".repeat(40),
            author: "B".into(),
            subject: "old".into(),
        },
    ]);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    app.handle_files_key(key(KeyCode::Char('j')));
    assert_eq!(app.files.history_selected, 1);
    let revision = app.files.history_diff_revision;
    app.complete_file_history_diff(
        revision.wrapping_sub(1),
        &"b".repeat(40),
        "a",
        Err(rootcause::Report::new(
            crate::repository::RepositoryError::Operation("obsolete"),
        )),
    );
    app.complete_file_history_diff(
        revision,
        &"a".repeat(40),
        "a",
        Err(rootcause::Report::new(
            crate::repository::RepositoryError::Operation("wrong commit"),
        )),
    );
    app.complete_file_history_diff(
        revision,
        &"b".repeat(40),
        "other",
        Err(rootcause::Report::new(
            crate::repository::RepositoryError::Operation("wrong path"),
        )),
    );
    assert!(app.files.history_error.is_none());
    app.complete_file_history_diff(
        revision,
        &"b".repeat(40),
        "a",
        Err(rootcause::Report::new(
            crate::repository::RepositoryError::Operation("current error"),
        )),
    );
    assert_eq!(app.files.history_error.as_deref(), Some("current error"));
    let backend = ratatui::backend::TestBackend::new(100, 20);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| app.draw(frame, &mut crate::app::RenderState::default()))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text = buffer
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect::<String>();
    assert!(text.contains("File history"));
    assert!(!text.contains("Tracked files"));
    assert!(text.contains("current error"));
    assert_eq!(buffer[(2, 3)].fg, crate::app::style::palette().muted);
    assert_eq!(buffer[(11, 3)].fg, Color::Reset);
    assert_eq!(buffer[(16, 3)].fg, crate::app::style::palette().muted);
    assert_eq!(
        buffer[(1, 4)].bg,
        widgets::selection_style(true).bg.unwrap()
    );
    app.handle_files_key(key(KeyCode::Tab));
    assert!(app.files.source_focus);
    app.handle_files_key(key(KeyCode::Esc));
    assert_eq!(app.files.request.mode, Mode::History);
    app.handle_files_key(key(KeyCode::Esc));
    assert_eq!(app.files.request.mode, Mode::Source);
    assert_eq!(app.files.tree.selected_file().unwrap().0, b"a");
}

#[test]
fn source_projection_limits_columns_and_sanitizes_controls() {
    let text = format!("{}\u{1b}bad", "x".repeat(100_000));
    let spans = source_spans(&text, &[], 10, 20, Color::Reset);
    assert_eq!(spans.len(), 20);
    assert_eq!(
        source_spans("a\u{1b}b", &[], 0, 10, Color::Reset)
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>(),
        "ab"
    );
}
use crate::app::diff::{DiffPreview, DiffTarget};
