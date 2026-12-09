use super::state::NoteAction;
use crate::app::diff::DiffPreview;
use crate::app::review::{ReviewPath, Side, Target};
use crate::app::status::Focus;
use crate::app::style::Palette;
use crate::app::tests::{
    added_line, buffer_text, deleted_line, header_line, key, loaded_status_diff, one_hunk, press,
    reducer, send, unopened_settings,
};
use crate::app::update::{EditTarget, ExternalReply, Input};
use crate::app::{App, Message, View, review};
use crate::repository::files::{Content, FileLoad, Mode, Source};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::Instant;

fn line_target(path: &str, side: Side, number: u32) -> Target {
    let line = match side {
        Side::Old => deleted_line(number, "line"),
        Side::New => added_line(number, "line"),
    };
    let diff = one_hunk(vec![line]);
    review::diff_note(&diff, ReviewPath::Status(path.into()), 0, None)
        .unwrap_or_else(|rejection| panic!("{}", rejection.message()))
}

/// Status with diff of `a` focused on its added line.
fn app() -> App {
    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    app.status.focus = Focus::Diff;
    app.diff.open(loaded_status_diff(
        "a",
        one_hunk(vec![
            header_line("@@ -1 +1 @@"),
            deleted_line(1, "old"),
            added_line(1, "new"),
        ]),
    ));
    app.diff.selected = 2;
    app
}

fn type_keys(app: &mut App, keys: &str) {
    for character in keys.chars() {
        press(app, KeyCode::Char(character));
    }
}

fn rendered(app: &App, width: u16, height: u16) -> String {
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| app.draw_diff(frame, frame.area(), &Palette::for_test()))
        .unwrap();
    buffer_text(terminal.backend().buffer())
}

fn load_source(app: &mut App, lines: &[&str]) {
    app.files.request.mode = Mode::Source;
    let request = app.files.request.clone();
    assert!(reducer(app, 1).complete_files(FileLoad::Loaded {
        request,
        paths: vec![b"a".to_vec()],
        path: Some(b"a".to_vec()),
        content: Content::Source(Source {
            lines: lines.iter().map(|&line| line.into()).collect(),
            text: lines.join("\n"),
            snapshot: 1,
        }),
    }));
}

#[test]
fn external_edit_replaces_comment_text() {
    let mut app = app();
    assert!(reducer(&mut app, 0).open_note());
    app.foreground.note_editor_mut().unwrap().error = Some("previous error".into());
    reducer(&mut app, 0).complete_external(ExternalReply::Edited {
        target: EditTarget::Note,
        result: Ok("β\n界".into()),
    });
    let editor = app.foreground.note_editor().unwrap();
    assert_eq!(editor.text(), "β\n界");
    assert!(editor.error.is_none());
    assert!(editor.dirty());
}

#[test]
fn uncertain_relocation_marks_the_card_stale() {
    let mut app = app();
    assert!(reducer(&mut app, 0).open_note());
    reducer(&mut app, 0).paste_note("line feedback");
    reducer(&mut app, 0).save_note_editor();
    assert!(!rendered(&app, 72, 20).contains("stale ·"));
    app.review.reconcile("a", &[]);
    assert!(rendered(&app, 72, 20).contains("stale · Comment on line 1"));
}

#[test]
fn note_paste_and_shift_enter_do_not_save_and_invalid_save_keeps_editor() {
    let mut app = app();
    reducer(&mut app, 0).open_note();
    reducer(&mut app, 0).handle_note_editor_key(key(KeyCode::Enter));
    assert!(app.foreground.note_editor().unwrap().error.is_some());
    assert_eq!(app.review.notes().len(), 0);
    send(
        &mut app,
        Message::Input(Input::Paste("first\r\nsecond\u{1b}".into())),
    );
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
    let mut app = app();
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
    let mut app = app();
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
fn dd_deletes_the_active_comment() {
    let mut app = app();
    app.review
        .add(
            "file".into(),
            Target::File {
                path: ReviewPath::Status("a".into()),
            },
        )
        .unwrap();
    app.review
        .add("line".into(), line_target("a", Side::New, 1))
        .unwrap();
    app.diff.selected = 0;
    for id in [0, 1] {
        type_keys(&mut app, "]n");
        assert_eq!(app.notes.active, Some(id));
    }
    type_keys(&mut app, "dd");
    let [note] = app.review.notes() else {
        panic!("expected one note")
    };
    assert_eq!(note.text, "file");
}

#[test]
fn help_cancels_half_typed_delete() {
    let mut app = app();
    app.review
        .add("line".into(), line_target("a", Side::New, 1))
        .unwrap();
    type_keys(&mut app, "d?");
    press(&mut app, KeyCode::Esc);
    type_keys(&mut app, "d");
    assert_eq!(app.review.notes().len(), 1);
}

#[test]
fn note_positions_find_shown_lines_and_put_the_rest_at_the_top() {
    let mut app = app();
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
fn reverse_range_editor_stays_visible() {
    let mut app = app();
    app.diff.open(loaded_status_diff(
        "a",
        one_hunk((1..=20).map(|number| added_line(number, "row")).collect()),
    ));
    app.diff.selected = 2;
    app.diff.visual_anchor = Some(15);
    assert!(reducer(&mut app, 0).open_note());
    reducer(&mut app, 0).paste_note("range comment");
    let text = rendered(&app, 64, 10);
    assert!(text.contains("range comment▏"));
    assert!(text.contains("Comment on lines 3–16"));
}

#[test]
fn file_editor_stays_visible_without_a_diff() {
    let mut app = app();
    let key = app.diff.status_key().unwrap().clone();
    app.diff.open(DiffPreview::UnavailableStatus(key));
    reducer(&mut app, 0).open_file_note();
    reducer(&mut app, 0).paste_note("file comment");
    assert!(rendered(&app, 64, 10).contains("file comment▏"));
}

#[test]
fn stale_source_navigation_clamps_the_line_and_keeps_comment_editable() {
    let mut app = app();
    app.view = View::Files;
    load_source(&mut app, &["remaining"]);
    app.files.source_focus = true;
    app.review
        .add(
            "stale comment".into(),
            Target::source_lines("a".into(), &vec!["line".into(); 100], 89, 99).unwrap(),
        )
        .unwrap();
    app.review.mark_untracked_sources(|_| false);
    type_keys(&mut app, "]n");
    assert_eq!(app.files.selected(), 0);
    assert_eq!(app.notes.active, Some(0));
    press(&mut app, KeyCode::Char('e'));
    assert_eq!(
        app.foreground.note_editor().unwrap().text(),
        "stale comment"
    );
}

mod card {
    use super::line_target;
    use crate::app::notes::state::NoteEditor;
    use crate::app::review::{Review, ReviewPath, Side, Target};
    use crate::app::ui::notes::card::{COMMENT_CARD_MAX_WIDTH, note_editor_projection, note_lines};
    use crate::app::{style::Palette, ui::notes};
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
    fn narrow_saved_comment_paints_joined_emoji() {
        let mut review = Review::default();
        review
            .add(
                "❤️ab".into(),
                Target::File {
                    path: ReviewPath::Status("f".into()),
                },
            )
            .unwrap();
        let note = review.notes().first().unwrap();
        let rows = note_lines(note, 6, 6, &Palette::for_test());
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(6, 6)).unwrap();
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
    fn empty_comment_card_shows_heading_and_placeholder() {
        let (rows, _) = note_editor_projection(&editor(""), 80, 20, &Palette::for_test());
        let contents = text(&rows);
        assert!(contents.starts_with("  ▌ Comment on line 3"));
        assert!(contents.contains("Write a comment…"));
        assert!(!contents.contains("very/long/path"));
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
                assert!(text(&rows).len() <= width.saturating_mul(height).saturating_mul(4));
            }
        }
    }

    #[test]
    fn saved_comment_card_marks_stale_targets() {
        let mut review = Review::default();
        let commit = "1".repeat(40);
        review
            .add(
                "Please simplify this expression.".into(),
                Target::File {
                    path: ReviewPath::Commit {
                        id: commit.clone(),
                        path: "do/not/repeat/me.rs".into(),
                    },
                },
            )
            .unwrap();
        review.mark_commit_stale(&commit);
        let contents = text(&note_lines(
            review.notes().first().unwrap(),
            80,
            20,
            &Palette::for_test(),
        ));
        assert!(contents.contains("stale · Comment on this file"));
        assert!(!contents.contains("do/not/repeat"));
    }

    #[test]
    fn long_saved_comment_is_truncated() {
        let mut review = Review::default();
        review
            .add(
                "long line ".repeat(100_000),
                Target::File {
                    path: ReviewPath::Status("a".into()),
                },
            )
            .unwrap();
        let rows = note_lines(
            review.notes().first().unwrap(),
            80,
            20,
            &Palette::for_test(),
        );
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
