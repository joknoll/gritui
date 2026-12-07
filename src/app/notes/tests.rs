use super::state::{NoteAction, NoteEditor};
use crate::app::diff::{DiffPreview, DiffTarget};
use crate::app::history::HistoryFocus;
use crate::app::keymap::TextEdit;
use crate::app::review::Side;
use crate::app::review::{ReviewPath, Target};
use crate::app::status::Focus;
use crate::app::style::Palette;
use crate::app::tests::loaded_status_diff;
use crate::app::tests::{TestApp, reducer};
use crate::app::ui::notes::RowProjection;
use crate::app::ui::notes::card::note_editor_projection;
use crate::app::{App, View, review};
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
use crate::repository::files::{Content, FileCommit, FileLoad, Mode, Source};
use crate::repository::{Command, Completion, Hunk};

fn editor(text: &str) -> NoteEditor {
    NoteEditor::new(
        None,
        Target::File {
            path: ReviewPath::Status("a".into()),
        },
        text.into(),
    )
}

fn line_target(path: &str, side: Side, number: u32) -> Target {
    let (line_type, old_lineno, new_lineno) = match side {
        Side::Old => (DiffLineType::Delete, Some(number), None),
        Side::New => (DiffLineType::Add, None, Some(number)),
    };
    let diff = FileDiff {
        hunks: vec![Hunk {
            header_hash: 42,
            lines: vec![DiffLine {
                line_type,
                content: "line".into(),
                position: DiffLinePosition {
                    old_lineno,
                    new_lineno,
                },
            }],
        }],
        lines: 1,
        ..Default::default()
    };
    review::diff_note(&diff, ReviewPath::Status(path.into()), 0, None)
        .unwrap_or_else(|rejection| panic!("{}", rejection.message()))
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

fn load_file_preview(app: &mut App, mode: Mode, content: Content) -> Vec<crate::app::Effect> {
    app.files.request.mode = mode;
    let request = app.files.request.clone();
    let mut update = reducer(app, 1);
    assert!(update.complete_files(FileLoad::Loaded {
        request,
        paths: vec![b"a".to_vec()],
        path: Some(b"a".to_vec()),
        content,
    }));
    update.effects
}

#[test]
fn note_cursor_edits_unicode_and_moves_across_lines() {
    let mut editor = editor("a界b\néx");
    editor.edit(TextEdit::Home);
    editor.edit(TextEdit::Right);
    editor.edit(TextEdit::Insert('!'));
    assert_eq!(editor.text(), "a界b\né!x");
    editor.edit(TextEdit::Backspace);
    editor.edit(TextEdit::Delete);
    assert_eq!(editor.text(), "a界b\né");
    editor.edit(TextEdit::Up);
    assert_eq!(editor.cursor_parts(), ("a", "界b\né"));
    editor.edit(TextEdit::Delete);
    assert_eq!(editor.text(), "ab\né");
    editor.edit(TextEdit::End);
    editor.edit(TextEdit::Down);
    assert_eq!(editor.cursor_parts(), ("ab\né", ""));
}

#[test]
fn cursor_rejects_bad_boundaries_and_external_edit_replaces_text() {
    use crate::app::update::{EditTarget, ExternalReply};

    let (_dir, mut app) = app();
    assert!(reducer(&mut app, 0).open_note());
    reducer(&mut app, 0).paste_note("é");
    let editor = app.foreground.note_editor_mut().unwrap();
    assert!(!editor.move_to(1));
    assert!(!editor.move_to(3));
    assert_eq!(editor.cursor_parts(), ("é", ""));
    assert!(editor.move_to(0));
    editor.error = Some("previous error".into());
    reducer(&mut app, 0).complete_external(ExternalReply::Edited {
        target: EditTarget::Note,
        result: Ok("β\n界".into()),
    });
    let editor = app.foreground.note_editor_mut().unwrap();
    assert_eq!(editor.cursor_parts(), ("β\n界", ""));
    assert!(editor.error.is_none());
    assert!(editor.dirty());
    editor.edit(TextEdit::Backspace);
    editor.edit(TextEdit::Up);
    assert_eq!(editor.cursor_parts(), ("", "β\n"));
}

#[test]
fn uncertain_diff_relocation_marks_card_and_export_but_keeps_marker() {
    let (_dir, mut app) = app();
    assert!(reducer(&mut app, 0).open_note());
    reducer(&mut app, 0).paste_note("line feedback");
    reducer(&mut app, 0).save_note_editor();

    let palette = Palette::for_test();
    let rendered = |app: &App| {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(72, 20)).unwrap();
        terminal
            .draw(|frame| app.draw_diff(frame, frame.area(), &palette))
            .unwrap();
        let cells = &terminal.backend().buffer().content;
        let text = cells
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect::<String>();
        let marker = cells
            .iter()
            .any(|cell| cell.symbol() == "│" && cell.fg == palette.comment);
        (text.contains("stale · Comment on line 1"), marker)
    };
    assert_eq!(rendered(&app), (false, true));
    let positions = app.note_positions();
    app.review.reconcile("a", &[]);
    assert_eq!(app.note_positions(), positions);
    assert_eq!(rendered(&app), (true, true));
    assert_eq!(
        review::markdown(app.review.draft()).unwrap(),
        "## Review notes\n\n1. **`a:1` (stale)** line feedback\n"
    );
    app.review.mark_content_unavailable("a");
    assert_eq!(rendered(&app), (true, false));
    app.review.reconcile(
        "a",
        &[(Side::Old, 1, "old".into()), (Side::New, 1, "new".into())],
    );
    assert_eq!(rendered(&app), (false, true));
}

#[test]
fn note_paste_and_shift_enter_do_not_save_and_invalid_save_keeps_editor() {
    let (_dir, mut app) = app();
    reducer(&mut app, 0).open_note();
    reducer(&mut app, 0).handle_note_editor_key(key(KeyCode::Enter));
    assert!(app.foreground.note_editor().unwrap().error.is_some());
    assert_eq!(app.review.notes().len(), 0);
    assert!(app.handle(Event::Paste("first\r\nsecond\u{1b}".into())));
    reducer(&mut app, 0).handle_note_editor_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
    reducer(&mut app, 0).handle_note_editor_key(key(KeyCode::Char('x')));
    assert_eq!(
        app.foreground.note_editor().unwrap().text(),
        "first\nsecond\nx"
    );
    assert_eq!(app.review.notes().len(), 0);
    reducer(&mut app, 0)
        .handle_note_editor_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert!(app.foreground.note_editor().is_none());
    assert_eq!(app.review.notes().first().unwrap().text, "first\nsecond\nx");
}

#[test]
fn cancelling_changed_comment_requires_confirmation() {
    let (_dir, mut app) = app();
    reducer(&mut app, 0).open_note();
    reducer(&mut app, 0).paste_note("keep me");
    reducer(&mut app, 0).handle_note_editor_key(key(KeyCode::Esc));
    assert!(app.foreground.note_editor().unwrap().discard_confirmation);
    reducer(&mut app, 0).handle_note_editor_key(key(KeyCode::Char('n')));
    assert_eq!(app.foreground.note_editor().unwrap().text(), "keep me");
    reducer(&mut app, 0).handle_note_editor_key(key(KeyCode::Esc));
    reducer(&mut app, 0).handle_note_editor_key(key(KeyCode::Char('y')));
    assert!(app.foreground.note_editor().is_none());
}

#[test]
fn overlapping_comments_use_a_chooser_and_respect_diff_side() {
    let (_dir, mut app) = app();
    app.review
        .add("old note".into(), line_target("a", Side::Old, 1))
        .unwrap();
    app.review
        .add("new note".into(), line_target("a", Side::New, 1))
        .unwrap();
    app.review
        .add(
            "file note".into(),
            Target::File {
                path: ReviewPath::Status("a".into()),
            },
        )
        .unwrap();
    assert_eq!(app.matching_note_ids(), vec![1, 2]);
    reducer(&mut app, 0).choose_note(NoteAction::Edit);
    assert!(
        matches!(&app.foreground, crate::app::overlay::Foreground::Menu(crate::app::overlay::Menu {
            purpose: crate::app::overlay::MenuPurpose::Notes { ids, .. },
            ..
        }) if ids == &[1, 2])
    );
    reducer(&mut app, 0).handle_menu_key(key(KeyCode::Enter));
    assert_eq!(app.foreground.note_editor().unwrap().text(), "new note");
}

#[test]
fn note_navigation_visits_overlapping_comments_and_dd_is_consistent() {
    let (_dir, mut app) = app();
    app.review
        .add(
            "one".into(),
            Target::File {
                path: ReviewPath::Status("a".into()),
            },
        )
        .unwrap();
    app.review
        .add("two".into(), line_target("a", Side::New, 1))
        .unwrap();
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
    let id = app.review.notes().first().unwrap().id;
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
    assert!(reducer(&mut app, 0).open_file_note());
    reducer(&mut app, 0).paste_note("commit comment");
    reducer(&mut app, 0).save_note_editor();
    app.handle_key(key(KeyCode::Char('d')));
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.review.notes().len(), 0);
    app.view = View::Files;
    load_file_preview(
        &mut app,
        Mode::Source,
        Content::Unavailable("No preview".into()),
    );
    app.files.source_focus = true;
    app.review
        .add("source".into(), Target::SourceFile { path: "a".into() })
        .unwrap();
    app.handle_key(key(KeyCode::Char('d')));
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.review.notes().len(), 0);
    let effects = load_file_preview(
        &mut app,
        Mode::History,
        Content::History(vec![FileCommit {
            id: "a".repeat(40),
            author: "A".into(),
            subject: "s".into(),
        }]),
    );
    let (origin, revision, id, path) = effects
        .into_iter()
        .find_map(|effect| {
            let crate::app::Effect::Repository(Command::CommitFileDiff {
                origin,
                revision,
                id,
                path,
            }) = effect
            else {
                return None;
            };
            Some((origin, revision, id, path))
        })
        .expect("history diff request");
    let diff = app.diff.file().unwrap().clone();
    app.complete(Completion::CommitFileDiff {
        origin,
        revision,
        id,
        path,
        result: Ok(diff),
    });
    app.files.set_selected(1);
    assert!(reducer(&mut app, 0).open_note());
    let target = app.foreground.take_note_editor().unwrap().target;
    app.review.add("history".into(), target).unwrap();
    app.handle_key(key(KeyCode::Char('d')));
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.review.notes().len(), 0);
}

#[test]
fn note_positions_find_shown_lines_and_put_the_rest_at_the_top() {
    let (_dir, mut app) = app();
    let lines = |side, line| line_target("a", side, line);
    for target in [
        lines(Side::New, 1),
        lines(Side::Old, 1),
        lines(Side::New, 9),
        Target::File {
            path: ReviewPath::Status("b".into()),
        },
        Target::SourceFile { path: "a".into() },
    ] {
        app.review.add("note".into(), target).unwrap();
    }
    assert_eq!(app.note_positions(), [(2, 0), (1, 1), (0, 2)]);
    let key = app.diff.status_key().unwrap().clone();
    app.diff.open(DiffPreview::UnavailableStatus(key));
    assert_eq!(app.note_positions(), [(0, 0), (0, 1), (0, 2)]);
}

#[test]
fn note_rendering_stays_bounded_and_keeps_long_editor_cursor_visible() {
    let (_dir, mut app) = app();
    reducer(&mut app, 0).open_note();
    reducer(&mut app, 0).paste_note(&"long line words\n".repeat(20_000));
    let palette = Palette::for_test();
    for (width, height) in [(32, 8), (100, 20), (12, 4)] {
        let editor = app.foreground.note_editor().unwrap();
        let (rows, cursor) = note_editor_projection(editor, width, height, &palette);
        assert!(rows.len() <= height.max(4));
        assert!(cursor < rows.len());
        assert!(
            rows.get(cursor)
                .unwrap()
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
            .draw(|frame| app.draw_diff(frame, frame.area(), &palette))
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
    assert!(projection.finish().iter().any(|line| {
        line.spans
            .first()
            .is_some_and(|span| span.content == "selected")
    }));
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
    assert!(reducer(&mut app, 0).open_note());
    reducer(&mut app, 0).paste_note("range comment");
    let render = |app: &App| {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(64, 10)).unwrap();
        terminal
            .draw(|frame| app.draw_diff(frame, frame.area(), &Palette::for_test()))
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
    app.foreground = crate::app::overlay::Foreground::None;
    let key = app.diff.status_key().unwrap().clone();
    app.diff.open(DiffPreview::UnavailableStatus(key));
    reducer(&mut app, 0).open_file_note();
    reducer(&mut app, 0).paste_note("file comment");
    assert!(render(&app).contains("file comment▏"));
}

#[test]
fn stale_source_navigation_clamps_the_line_and_keeps_comment_editable() {
    let (_dir, mut app) = app();
    app.view = View::Files;
    load_file_preview(
        &mut app,
        Mode::Source,
        Content::Source(Source {
            lines: vec!["remaining".into()],
            text: "remaining".into(),
            snapshot: 1,
        }),
    );
    app.files.source_focus = true;
    app.review
        .add(
            "stale comment".into(),
            Target::source_lines("a".into(), &vec!["line".into(); 100], 89, 99).unwrap(),
        )
        .unwrap();
    app.review.mark_untracked_sources(|_| false);
    app.handle_key(key(KeyCode::Char(']')));
    app.handle_key(key(KeyCode::Char('n')));
    assert_eq!(app.files.selected(), 0);
    assert_eq!(app.notes.active, Some(0));
    app.handle_key(key(KeyCode::Char('e')));
    assert_eq!(
        app.foreground.note_editor().unwrap().text(),
        "stale comment"
    );
}

mod card {
    use super::{NoteEditor, line_target};
    use crate::app::review::{Review, ReviewPath, Side, Target};
    use crate::app::ui::notes::card::{COMMENT_CARD_MAX_WIDTH, note_editor_projection, note_lines};
    use crate::app::{style::Palette, ui::notes};
    use ratatui::style::Color;
    use ratatui::text::Line;
    use ratatui::widgets::Paragraph;

    fn editor(text: &str) -> NoteEditor {
        NoteEditor::new(
            None,
            line_target(
                "a/very/long/path/that/should/not/be/repeated/in/the/comment/card.rs",
                Side::New,
                3,
            ),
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
    fn narrow_saved_comment_paints_joined_emoji_with_legacy_cutoff() {
        let mut review = Review::default();
        review
            .add(
                "❤️a".into(),
                Target::File {
                    path: ReviewPath::Status("f".into()),
                },
            )
            .unwrap();
        let note = review.notes().first().unwrap();
        let rows = note_lines(note, 5, 6, &Palette::for_test());
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(5, 6)).unwrap();
        terminal
            .draw(|frame| frame.render_widget(Paragraph::new(rows), frame.area()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        for (x, expected) in [(0, "▌"), (2, "❤️"), (4, "…")] {
            assert_eq!(
                buffer.cell((x, 1)).map(ratatui::buffer::Cell::symbol),
                Some(expected)
            );
        }
    }

    #[test]
    fn empty_comment_block_has_a_heading_three_input_rows_and_placeholder() {
        let palette = Palette::for_test();
        let (rows, cursor) = note_editor_projection(&editor(""), 80, 20, &palette);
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
        assert!(rows.iter().all(|row| row.spans.get(1).is_some_and(|bar| {
            bar.style.fg == Some(palette.comment) && bar.style.bg == Some(palette.surface)
        })));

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
                    assert_eq!(buffer[(x, y)].bg, palette.accent);
                } else {
                    assert_eq!(buffer[(x, y)].bg, palette.surface);
                }
            }
        }
        assert_eq!(buffer[(2, 0)].fg, palette.comment);
    }

    #[test]
    fn comment_cards_fit_tiny_panes_unicode_and_wide_terminals() {
        let palette = Palette::for_test();
        for width in [0, 1, 2, 3, 4, 5, 8, 12, 20, 40, 80, 200] {
            for height in [0, 1, 2, 3, 4, 6, 8, 20] {
                let (rows, cursor) =
                    note_editor_projection(&editor("界é\nsecond line"), width, height, &palette);
                assert!(
                    rows.len() <= height,
                    "{width}×{height}: {} rows",
                    rows.len()
                );
                assert!(rows.iter().all(|row| row.width() <= width));
                if width > 0 && height > 0 {
                    assert!(cursor < rows.len());
                    assert!(
                        rows.get(cursor)
                            .unwrap()
                            .spans
                            .iter()
                            .any(|span| span.content.contains('▏'))
                    );
                }
            }
        }
        let (rows, _) = note_editor_projection(&editor(""), 200, 30, &palette);
        assert!(
            rows.iter()
                .all(|row| row.width() == COMMENT_CARD_MAX_WIDTH + 2)
        );
    }

    #[test]
    fn long_comment_keeps_cursor_visible_inside_bounded_card() {
        let palette = Palette::for_test();
        let content = "a long comment with Unicode 界 and multiple lines\n".repeat(50_000);
        let mut editor = editor(&content);
        for cursor in [
            0,
            content.floor_char_boundary(content.len() / 2),
            content.len(),
        ] {
            assert!(editor.move_to(cursor));
            for (width, height) in [(80, 20), (32, 8), (12, 4)] {
                let (rows, cursor_row) = note_editor_projection(&editor, width, height, &palette);
                assert!(rows.len() <= height);
                assert!(rows.iter().all(|row| row.width() <= width));
                assert!(
                    rows.get(cursor_row)
                        .unwrap()
                        .spans
                        .iter()
                        .any(|span| span.content.contains('▏'))
                );
                assert!(
                    rows.get(cursor_row)
                        .unwrap()
                        .spans
                        .iter()
                        .any(|span| span.content == "▏" && span.style.bg == Some(palette.accent))
                );
                assert!(text(&rows).len() <= width.saturating_mul(height).saturating_mul(4));
            }
        }
    }

    #[test]
    fn saved_comment_card_is_muted_and_marks_stale_targets() {
        let mut review = Review::default();
        let commit = "1".repeat(40);
        review
            .add(
                "Please simplify this expression.\nThe second line should remain visible.".into(),
                Target::File {
                    path: ReviewPath::Commit {
                        id: commit.clone(),
                        path: "do/not/repeat/me.rs".into(),
                    },
                },
            )
            .unwrap();
        review.mark_commit_stale(&commit);
        let note = review.notes().first().unwrap();
        let palette = Palette::for_test();
        let rows = note_lines(note, 80, 20, &palette);
        let contents = text(&rows);
        assert!(contents.contains("stale · Comment on this file"));
        assert!(contents.contains("second line should remain visible"));
        assert!(!contents.contains("do/not/repeat"));
        assert!(rows.iter().all(|row| row.width() == 80));
        let heading = rows.first().unwrap();
        assert_eq!(
            heading.spans.get(1).unwrap().style.fg,
            Some(palette.comment)
        );
        assert!(
            heading
                .spans
                .iter()
                .any(|span| span.content.contains("stale")
                    && span.style.fg == Some(palette.attention))
        );
        review.edit(note.id, "long line ".repeat(100_000));
        let rows = note_lines(review.notes().first().unwrap(), 80, 20, &palette);
        assert!(rows.len() <= 10);
        assert!(text(&rows).contains("e to read more"));
    }

    #[test]
    fn invalid_comment_error_stays_inside_the_card() {
        let mut editor = editor("");
        editor.error = Some("Comment cannot be blank".into());
        let palette = Palette::for_test();
        let (rows, cursor) = note_editor_projection(&editor, 80, 20, &palette);
        assert_eq!(cursor, 1);
        assert!(rows.iter().all(|row| row.width() == 80));
        assert!(text(&rows).contains("Comment cannot be blank"));
        assert!(
            rows.iter()
                .flat_map(|row| &row.spans)
                .any(|span| span.content.contains("cannot be blank")
                    && span.style.fg == Some(palette.deleted))
        );
        let last = text(&rows).lines().last().unwrap().to_owned();
        assert!(last.starts_with("  ▌ Comment cannot be blank"));
    }

    #[test]
    fn inline_card_frame_survives_code_viewport_projection() {
        let palette = Palette::for_test();
        for height in [3, 4, 5, 6, 7, 8, 9, 12, 20] {
            let mut editor = editor(&"line of comment text\n".repeat(100));
            for position in [0, editor.text().len()] {
                assert!(editor.move_to(position));
                let (rows, cursor) = note_editor_projection(&editor, 80, height, &palette);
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
