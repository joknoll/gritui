use super::card::note_editor_projection;
use super::state::{NoteAction, NoteEditor};
use super::view::RowProjection;
use crate::app::diff::{DiffPreview, DiffTarget};
use crate::app::history::HistoryFocus;
use crate::app::keymap::TextEdit;
use crate::app::review::Side;
use crate::app::review::{ReviewPath, Target};
use crate::app::status::Focus;
use crate::app::tests::TestApp;
use crate::app::tests::loaded_status_diff;
use crate::app::*;
use crate::repository::DiffLine;
use crate::repository::DiffLinePosition;
use crate::repository::DiffLineType;
use crate::repository::FileDiff;
use crossterm::event::Event;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;
use ratatui::text::Line;

use crate::fixture::init_repo;
use crate::repository::Hunk;
use crate::repository::files::{Content, Mode};

fn editor(text: &str) -> NoteEditor {
    NoteEditor::new(
        None,
        Target::File {
            path: ReviewPath::Status("a".into()),
        },
        None,
        text.into(),
    )
}

fn app() -> (tempfile::TempDir, TestApp) {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let mut app = TestApp::new(dir.path().to_owned(), View::Status, 30, None, None);
    app.status.focus = Focus::Diff;
    app.diff.open(loaded_status_diff(
        "a",
        FileDiff {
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
        },
    ));
    app.diff.selected = 2;
    (dir, app)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn note_cursor_edits_unicode_and_moves_across_lines() {
    let mut editor = editor("a界b\néx");
    editor.edit(TextEdit::Home);
    editor.edit(TextEdit::Right);
    editor.edit(TextEdit::Insert('!'));
    assert_eq!(editor.text, "a界b\né!x");
    editor.edit(TextEdit::Backspace);
    editor.edit(TextEdit::Delete);
    assert_eq!(editor.text, "a界b\né");
    editor.edit(TextEdit::Up);
    assert_eq!(editor.cursor, 1);
    editor.edit(TextEdit::Delete);
    assert_eq!(editor.text, "ab\né");
    editor.edit(TextEdit::End);
    editor.edit(TextEdit::Down);
    assert_eq!(editor.cursor, editor.text.len());
}

#[test]
fn note_paste_and_shift_enter_do_not_save_and_invalid_save_keeps_editor() {
    let (_dir, mut app) = app();
    app.open_note();
    app.handle_note_editor_key(key(KeyCode::Enter));
    assert!(app.notes.editor.as_ref().unwrap().error.is_some());
    assert_eq!(app.review.notes().len(), 0);
    assert!(app.handle(Event::Paste("first\r\nsecond\u{1b}".into())));
    app.handle_note_editor_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
    app.handle_note_editor_key(key(KeyCode::Char('x')));
    assert_eq!(app.notes.editor.as_ref().unwrap().text, "first\nsecond\nx");
    assert_eq!(app.review.notes().len(), 0);
    app.handle_note_editor_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(app.notes.editor.is_none());
    assert_eq!(app.review.notes()[0].text, "first\nsecond\nx");
}

#[test]
fn cancelling_changed_comment_requires_confirmation() {
    let (_dir, mut app) = app();
    app.open_note();
    app.paste_note("keep me");
    app.handle_note_editor_key(key(KeyCode::Esc));
    assert!(app.notes.editor.as_ref().unwrap().discard_confirmation);
    app.handle_note_editor_key(key(KeyCode::Char('n')));
    assert_eq!(app.notes.editor.as_ref().unwrap().text, "keep me");
    app.handle_note_editor_key(key(KeyCode::Esc));
    app.handle_note_editor_key(key(KeyCode::Char('y')));
    assert!(app.notes.editor.is_none());
}

#[test]
fn overlapping_comments_use_a_chooser_and_respect_diff_side() {
    let (_dir, mut app) = app();
    app.review.add(
        "old note".into(),
        Target::Lines {
            path: ReviewPath::Status("a".into()),
            side: Side::Old,
            start: 1,
            end: 1,
        },
        None,
    );
    app.review.add(
        "new note".into(),
        Target::Lines {
            path: ReviewPath::Status("a".into()),
            side: Side::New,
            start: 1,
            end: 1,
        },
        None,
    );
    app.review.add(
        "file note".into(),
        Target::File {
            path: ReviewPath::Status("a".into()),
        },
        None,
    );
    assert_eq!(app.matching_note_ids(), vec![1, 2]);
    app.choose_note(NoteAction::Edit);
    assert_eq!(app.notes.chooser.as_ref().unwrap().ids, vec![1, 2]);
    app.handle_note_chooser_key(key(KeyCode::Enter));
    assert_eq!(app.notes.editor.as_ref().unwrap().text, "new note");
}

#[test]
fn note_navigation_visits_overlapping_comments_and_dd_is_consistent() {
    let (_dir, mut app) = app();
    app.review.add(
        "one".into(),
        Target::File {
            path: ReviewPath::Status("a".into()),
        },
        None,
    );
    app.review.add(
        "two".into(),
        Target::Lines {
            path: ReviewPath::Status("a".into()),
            side: Side::New,
            start: 1,
            end: 1,
        },
        None,
    );
    app.diff.selected = 0;
    for id in [0, 1] {
        app.handle_key(key(KeyCode::Char(']')));
        app.handle_key(key(KeyCode::Char('n')));
        assert_eq!(app.notes.active, Some(id));
    }
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.review.notes().len(), 2);
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.review.notes().len(), 1);
    let id = app.review.notes()[0].id;
    app.review.delete(id);
    app.view = View::History;
    app.history.detail.open = true;
    app.history.detail.focus = HistoryFocus::Diff;
    let diff = app.diff.file().unwrap().clone();
    app.diff.open(DiffPreview::loaded(
        DiffTarget::Commit {
            revision: 0,
            id: "a".repeat(40),
            path: "a".into(),
        },
        diff,
    ));
    assert!(app.open_file_note());
    app.paste_note("commit comment");
    app.save_note_editor();
    app.handle_key(key(KeyCode::Char('d')));
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.review.notes().len(), 0);
    app.view = View::Files;
    app.files.path = Some("a".into());
    app.files.source_focus = true;
    app.review.add(
        "source".into(),
        Target::Source {
            path: "a".into(),
            range: None,
        },
        None,
    );
    app.handle_key(key(KeyCode::Char('d')));
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.review.notes().len(), 0);
    app.files.request.mode = Mode::History;
    app.files.history_diff = app.diff.file().cloned();
    app.files.content = Content::History(vec![crate::repository::files::FileCommit {
        id: "a".repeat(40),
        author: "A".into(),
        subject: "s".into(),
    }]);
    app.files.selected = 1;
    assert!(app.open_note());
    let target = app.notes.editor.take().unwrap().target;
    app.review.add("history".into(), target, None);
    app.handle_key(key(KeyCode::Char('d')));
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.review.notes().len(), 0);
}

#[test]
fn note_positions_find_shown_lines_and_put_the_rest_at_the_top() {
    let (_dir, mut app) = app();
    let lines = |side, line| Target::Lines {
        path: ReviewPath::Status("a".into()),
        side,
        start: line,
        end: line,
    };
    for target in [
        lines(Side::New, 1),
        lines(Side::Old, 1),
        lines(Side::New, 9),
        Target::File {
            path: ReviewPath::Status("b".into()),
        },
        Target::Source {
            path: "a".into(),
            range: None,
        },
    ] {
        app.review.add("note".into(), target, None);
    }
    assert_eq!(app.note_positions(), [(2, 0), (1, 1), (0, 2)]);
    let key = app.diff.status_key().unwrap().clone();
    app.diff.open(DiffPreview::UnavailableStatus(key));
    assert_eq!(app.note_positions(), [(0, 0), (0, 1), (0, 2)]);
}

#[test]
fn note_rendering_stays_bounded_and_keeps_long_editor_cursor_visible() {
    let (_dir, mut app) = app();
    app.open_note();
    app.paste_note(&"long line words\n".repeat(20_000));
    for (width, height) in [(32, 8), (100, 20), (12, 4)] {
        let editor = app.notes.editor.as_ref().unwrap();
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
    app.diff.open(loaded_status_diff(
        "a",
        FileDiff {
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
        },
    ));
    app.diff.selected = 2;
    app.diff.visual_anchor = Some(80);
    assert!(app.open_note());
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
    app.notes.editor = None;
    let key = app.diff.status_key().unwrap().clone();
    app.diff.open(DiffPreview::UnavailableStatus(key));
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
    app.files.content = Content::Source(crate::repository::files::Source {
        lines: vec!["remaining".into()],
        text: "remaining".into(),
        snapshot: 1,
    });
    app.review.add(
        "stale comment".into(),
        Target::Source {
            path: "a".into(),
            range: Some((90, 100)),
        },
        None,
    );
    app.review.mark_untracked_sources(|_| false);
    app.handle_key(key(KeyCode::Char(']')));
    app.handle_key(key(KeyCode::Char('n')));
    assert_eq!(app.files.selected, 0);
    assert_eq!(app.notes.active, Some(0));
    app.handle_key(key(KeyCode::Char('e')));
    assert_eq!(app.notes.editor.as_ref().unwrap().text, "stale comment");
}

mod card {
    use crate::app::notes::NoteEditor;
    use crate::app::notes::card::*;
    use crate::app::review::{ReviewPath, Side, Target};
    use crate::app::{notes, review};
    use ratatui::style::Color;
    use ratatui::text::Line;
    use ratatui::widgets::Paragraph;

    fn editor(text: &str) -> NoteEditor {
        NoteEditor::new(
            None,
            Target::Lines {
                path: ReviewPath::Status(
                    "a/very/long/path/that/should/not/be/repeated/in/the/comment/card.rs".into(),
                ),
                side: Side::New,
                start: 3,
                end: 3,
            },
            None,
            text.into(),
        )
    }

    fn text(rows: &[Line<'_>]) -> String {
        rows.iter()
            .map(|row| {
                row.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn empty_comment_block_has_a_heading_three_input_rows_and_placeholder() {
        let (rows, cursor) = note_editor_projection(&editor(""), 80, 20);
        assert_eq!(rows.len(), 4);
        assert_eq!(cursor, 1);
        assert!(rows.iter().all(|row| row.width() == 80));
        let contents = text(&rows);
        assert!(contents.contains("Comment on line 3"));
        assert!(contents.contains("Write a comment…"));
        // Key hints are in the footer, not in the block.
        assert!(!contents.contains("Enter save"));
        assert!(!contents.contains("very/long/path"));
        assert!(
            contents
                .lines()
                .next()
                .unwrap()
                .starts_with("  ▌ Comment on line 3")
        );
        assert!(contents.lines().all(|line| line.starts_with("  ▌ ")));
        assert!(rows.iter().all(|row| row.spans[1].style.fg
            == Some(crate::app::style::palette().comment)
            && row.spans[1].style.bg == crate::app::style::surface().bg));

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 8)).unwrap();
        terminal
            .draw(|frame| frame.render_widget(Paragraph::new(rows.clone()), frame.area()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        // The block is tinted from the bar to the right edge; only the cursor stands out.
        for y in 0..4 {
            assert_eq!(buffer[(0, y)].bg, Color::Reset);
            for x in 2..80 {
                if buffer[(x, y)].symbol() == "▏" {
                    assert_eq!(buffer[(x, y)].bg, crate::app::style::palette().accent);
                } else {
                    assert_eq!(buffer[(x, y)].bg, crate::app::style::palette().surface);
                }
            }
        }
        assert_eq!(buffer[(2, 0)].fg, crate::app::style::palette().comment);
    }

    #[test]
    fn comment_cards_fit_tiny_panes_unicode_and_wide_terminals() {
        for width in [0, 1, 2, 3, 4, 5, 8, 12, 20, 40, 80, 200] {
            for height in [0, 1, 2, 3, 4, 6, 8, 20] {
                let (rows, cursor) =
                    note_editor_projection(&editor("界é\nsecond line"), width, height);
                assert!(
                    rows.len() <= height,
                    "{width}×{height}: {} rows",
                    rows.len()
                );
                assert!(rows.iter().all(|row| row.width() <= width));
                if width > 0 && height > 0 {
                    assert!(cursor < rows.len());
                    assert!(
                        rows[cursor]
                            .spans
                            .iter()
                            .any(|span| span.content.contains('▏'))
                    );
                }
            }
        }
        let (rows, _) = note_editor_projection(&editor(""), 200, 30);
        assert!(
            rows.iter()
                .all(|row| row.width() == COMMENT_CARD_MAX_WIDTH + 2)
        );
    }

    #[test]
    fn long_comment_keeps_cursor_visible_inside_bounded_card() {
        let content = "a long comment with Unicode 界 and multiple lines\n".repeat(50_000);
        let mut editor = editor(&content);
        for cursor in [0, content.len() / 2, content.len()] {
            editor.cursor = cursor;
            while !editor.text.is_char_boundary(editor.cursor) {
                editor.cursor -= 1;
            }
            for (width, height) in [(80, 20), (32, 8), (12, 4)] {
                let (rows, cursor_row) = note_editor_projection(&editor, width, height);
                assert!(rows.len() <= height);
                assert!(rows.iter().all(|row| row.width() <= width));
                assert!(
                    rows[cursor_row]
                        .spans
                        .iter()
                        .any(|span| span.content.contains('▏'))
                );
                assert!(rows[cursor_row].spans.iter().any(|span| span.content == "▏"
                    && span.style.bg == Some(crate::app::style::palette().accent)));
                assert!(text(&rows).len() <= width * height * 4);
            }
        }
    }

    #[test]
    fn saved_comment_card_is_muted_and_marks_stale_targets() {
        let mut note = review::Note {
            id: 1,
            text: "Please simplify this expression.\nThe second line should remain visible.".into(),
            target: Target::File {
                path: ReviewPath::Status("do/not/repeat/me.rs".into()),
            },
            anchor: None,
            stale: true,
        };
        let rows = note_lines(&note, 80, 20);
        let contents = text(&rows);
        assert!(contents.contains("stale · Comment on this file"));
        assert!(contents.contains("second line should remain visible"));
        assert!(!contents.contains("do/not/repeat"));
        assert!(rows.iter().all(|row| row.width() == 80));
        assert_eq!(
            rows[0].spans[1].style.fg,
            Some(crate::app::style::palette().comment)
        );
        assert!(
            rows[0]
                .spans
                .iter()
                .any(|span| span.content.contains("stale")
                    && span.style.fg == Some(crate::app::style::palette().attention))
        );
        note.text = "long line ".repeat(100_000);
        let rows = note_lines(&note, 80, 20);
        assert!(rows.len() <= 10);
        assert!(text(&rows).contains("e to read more"));
    }

    #[test]
    fn invalid_comment_error_stays_inside_the_card() {
        let mut editor = editor("");
        editor.error = Some("Comment cannot be blank".into());
        let (rows, cursor) = note_editor_projection(&editor, 80, 20);
        assert_eq!(cursor, 1);
        assert!(rows.iter().all(|row| row.width() == 80));
        assert!(text(&rows).contains("Comment cannot be blank"));
        assert!(
            rows.iter()
                .flat_map(|row| &row.spans)
                .any(|span| span.content.contains("cannot be blank")
                    && span.style.fg == Some(crate::app::style::palette().deleted))
        );
        let last = text(&rows).lines().last().unwrap().to_owned();
        assert!(last.starts_with("  ▌ Comment cannot be blank"));
    }

    #[test]
    fn inline_card_frame_survives_code_viewport_projection() {
        for height in [3, 4, 5, 6, 7, 8, 9, 12, 20] {
            let mut editor = editor(&"line of comment text\n".repeat(100));
            for position in [0, editor.text.len()] {
                editor.cursor = position;
                let (rows, cursor) = note_editor_projection(&editor, 80, height);
                let mut projection = notes::RowProjection::new(height);
                for _ in 0..100 {
                    projection.push(Line::raw("code before"));
                }
                projection.focus_here(cursor);
                projection.extend(rows);
                for _ in 0..100 {
                    projection.push(Line::raw("code after"));
                }
                let contents = text(&projection.finish());
                assert!(
                    contents.contains("▌ Comment on line 3"),
                    "missing heading at {height} rows, cursor {position}"
                );
                assert!(contents.contains('▏'));
            }
        }
    }
}
