use super::card::note_editor_projection;
use super::state::NoteEditor;
use super::view::RowProjection;
use crate::app::tests::TestApp;
use crate::app::*;
use crate::app::{DiffKey, DiffLinePosition, Event};
use crate::repository::tracked_file::{Content, Mode};
use crate::repository::{Hunk, tests::init_repo};

fn editor(text: &str) -> NoteEditor {
    NoteEditor::new(None, Target::File { path: "a".into() }, None, text.into())
}

fn app() -> (tempfile::TempDir, TestApp) {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let mut app = TestApp::new(dir.path().to_owned(), View::Status, 30, None, None);
    app.status.focus = Focus::Diff;
    app.diff_key = Some(DiffKey {
        path: "a".into(),
        staged: false,
    });
    app.diff = Some(FileDiff {
        hunks: vec![Hunk {
            header_hash: 42,
            lines: vec![
                DiffLine {
                    line_type: DiffLineType::Header,
                    content: "@@ -1 +1 @@".into(),
                    ..Default::default()
                },
                DiffLine {
                    line_type: DiffLineType::Delete,
                    content: "old".into(),
                    position: DiffLinePosition {
                        old_lineno: Some(1),
                        new_lineno: None,
                    },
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
        lines: 3,
        ..Default::default()
    });
    app.diff_selected = 2;
    (dir, app)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn note_cursor_edits_unicode_and_moves_across_lines() {
    let mut editor = editor("a界b\néx");
    editor.input(key(KeyCode::Home));
    editor.input(key(KeyCode::Right));
    editor.input(key(KeyCode::Char('!')));
    assert_eq!(editor.text, "a界b\né!x");
    editor.input(key(KeyCode::Backspace));
    editor.input(key(KeyCode::Delete));
    assert_eq!(editor.text, "a界b\né");
    editor.input(key(KeyCode::Up));
    assert_eq!(editor.cursor, 1);
    editor.input(key(KeyCode::Delete));
    assert_eq!(editor.text, "ab\né");
    editor.input(key(KeyCode::End));
    editor.input(key(KeyCode::Down));
    assert_eq!(editor.cursor, editor.text.len());
}

#[test]
fn note_paste_and_shift_enter_do_not_save_and_invalid_save_keeps_editor() {
    let (_dir, mut app) = app();
    app.open_note(false);
    app.handle_note_editor_key(key(KeyCode::Enter));
    assert!(app.note_editor.as_ref().unwrap().error.is_some());
    assert_eq!(app.review.draft.notes.len(), 0);
    assert!(app.handle(Event::Paste("first\r\nsecond\u{1b}".into())));
    app.handle_note_editor_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
    app.handle_note_editor_key(key(KeyCode::Char('x')));
    assert_eq!(app.note_editor.as_ref().unwrap().text, "first\nsecond\nx");
    assert_eq!(app.review.draft.notes.len(), 0);
    app.handle_note_editor_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(app.note_editor.is_none());
    assert_eq!(app.review.draft.notes[0].text, "first\nsecond\nx");
}

#[test]
fn cancelling_changed_comment_requires_confirmation() {
    let (_dir, mut app) = app();
    app.open_note(false);
    app.paste_note("keep me");
    app.handle_note_editor_key(key(KeyCode::Esc));
    assert!(app.note_editor.as_ref().unwrap().discard_confirmation);
    app.handle_note_editor_key(key(KeyCode::Char('n')));
    assert_eq!(app.note_editor.as_ref().unwrap().text, "keep me");
    app.handle_note_editor_key(key(KeyCode::Esc));
    app.handle_note_editor_key(key(KeyCode::Char('y')));
    assert!(app.note_editor.is_none());
}

#[test]
fn overlapping_comments_use_a_chooser_and_respect_diff_side() {
    let (_dir, mut app) = app();
    app.review
        .add(
            "old note".into(),
            Target::Lines {
                path: "a".into(),
                side: Side::Old,
                start: 1,
                end: 1,
            },
            None,
        )
        .unwrap();
    app.review
        .add(
            "new note".into(),
            Target::Lines {
                path: "a".into(),
                side: Side::New,
                start: 1,
                end: 1,
            },
            None,
        )
        .unwrap();
    app.review
        .add("file note".into(), Target::File { path: "a".into() }, None)
        .unwrap();
    assert_eq!(app.matching_note_ids(), vec![1, 2]);
    app.edit_selected_note();
    assert_eq!(app.note_chooser.as_ref().unwrap().ids, vec![1, 2]);
    app.handle_note_chooser_key(key(KeyCode::Enter));
    assert_eq!(app.note_editor.as_ref().unwrap().text, "new note");
}

#[test]
fn note_navigation_visits_overlapping_comments_and_dd_is_consistent() {
    let (_dir, mut app) = app();
    app.review
        .add("one".into(), Target::File { path: "a".into() }, None)
        .unwrap();
    app.review
        .add(
            "two".into(),
            Target::Hunk {
                path: "a".into(),
                header: 42,
            },
            None,
        )
        .unwrap();
    app.diff_selected = 0;
    for id in [0, 1] {
        app.handle_key(key(KeyCode::Char(']')));
        app.handle_key(key(KeyCode::Char('n')));
        assert_eq!(app.active_note, Some(id));
    }
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.review.draft.notes.len(), 2);
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.review.draft.notes.len(), 1);
    app.view = View::History;
    app.history.detail = true;
    app.history.focus = HistoryFocus::Diff;
    app.handle_key(key(KeyCode::Char('d')));
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.review.draft.notes.len(), 0);
    app.view = View::Files;
    app.files.path = Some("a".into());
    app.files.source_focus = true;
    app.review
        .add(
            "source".into(),
            Target::Source {
                path: "a".into(),
                range: None,
            },
            None,
        )
        .unwrap();
    app.handle_key(key(KeyCode::Char('d')));
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.review.draft.notes.len(), 0);
    app.files.request.mode = Mode::History;
    app.files.history_diff = app.diff.clone();
    app.files.content = Content::History(vec![crate::repository::tracked_file::FileCommit {
        id: "a".repeat(40),
        author: "A".into(),
        subject: "s".into(),
    }]);
    assert!(app.open_note(true));
    let target = app.note_editor.take().unwrap().target;
    app.review.add("history".into(), target, None).unwrap();
    app.handle_key(key(KeyCode::Char('d')));
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.review.draft.notes.len(), 0);
}

#[test]
fn note_rendering_stays_bounded_and_keeps_long_editor_cursor_visible() {
    let (_dir, mut app) = app();
    app.open_note(false);
    app.paste_note(&"long line words\n".repeat(20_000));
    for (width, height) in [(32, 8), (100, 20), (12, 4)] {
        let editor = app.note_editor.as_ref().unwrap();
        let (rows, cursor) = note_editor_projection(editor, width, height);
        assert!(rows.len() <= height.max(4));
        assert!(cursor < rows.len());
        assert!(
            rows[cursor]
                .spans
                .iter()
                .any(|span| span.content.contains('▏'))
        );
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(
            u16::try_from(width).unwrap(),
            u16::try_from(height).unwrap(),
        ))
        .unwrap();
        terminal
            .draw(|frame| app.draw_diff(frame, frame.area()))
            .unwrap();
        assert!(
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .any(|cell| cell.symbol() == "▏")
        );
    }
    let mut projection = RowProjection::new(5);
    for _ in 0..10_000 {
        projection.push(Line::raw("before"));
        assert!(projection.rows.len() <= 5);
    }
    projection.focus_here(0);
    projection.push(Line::raw("selected"));
    for _ in 0..10_000 {
        projection.push(Line::raw("after"));
        assert!(projection.rows.len() <= 5);
    }
    assert!(
        projection
            .finish()
            .iter()
            .any(|line| line.spans[0].content == "selected")
    );
}

#[test]
fn reverse_range_editor_and_unavailable_file_editor_stay_visible() {
    let (_dir, mut app) = app();
    app.diff = Some(FileDiff {
        hunks: vec![Hunk {
            header_hash: 42,
            lines: (1..=100)
                .map(|number| DiffLine {
                    line_type: DiffLineType::Add,
                    content: format!("row {number}").into(),
                    position: DiffLinePosition {
                        old_lineno: None,
                        new_lineno: Some(number),
                    },
                })
                .collect(),
        }],
        lines: 100,
        ..Default::default()
    });
    app.diff_selected = 2;
    app.visual_anchor = Some(80);
    assert!(app.open_note(false));
    app.paste_note("range comment");
    let render = |app: &App| {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(64, 10)).unwrap();
        terminal
            .draw(|frame| app.draw_diff(frame, frame.area()))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect::<String>()
    };
    let text = render(&app);
    assert!(text.contains("range comment▏"));
    assert!(text.contains("Comment on lines 3–81"));
    app.note_editor = None;
    app.diff = None;
    app.open_file_note();
    app.paste_note("file comment");
    assert!(render(&app).contains("file comment▏"));
}

#[test]
fn stale_source_navigation_clamps_the_line_and_keeps_comment_editable() {
    let (_dir, mut app) = app();
    app.view = View::Files;
    app.files.path = Some("a".into());
    app.files.source_focus = true;
    app.files.content = Content::Source(crate::repository::tracked_file::Source {
        lines: vec!["remaining".into()],
        text: "remaining".into(),
        snapshot: 1,
    });
    app.review
        .add(
            "stale comment".into(),
            Target::Source {
                path: "a".into(),
                range: Some((90, 100)),
            },
            None,
        )
        .unwrap();
    app.review.draft.notes[0].stale = true;
    app.handle_key(key(KeyCode::Char(']')));
    app.handle_key(key(KeyCode::Char('n')));
    assert_eq!(app.files.selected, 0);
    assert_eq!(app.active_note, Some(0));
    app.handle_key(key(KeyCode::Char('e')));
    assert_eq!(app.note_editor.as_ref().unwrap().text, "stale comment");
}
