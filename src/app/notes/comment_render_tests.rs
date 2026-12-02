use super::*;
use crate::app::{notes, review};
use ratatui::widgets::Paragraph;

fn editor(text: &str) -> NoteEditor {
    NoteEditor::new(
        None,
        Target::Lines {
            path: "a/very/long/path/that/should/not/be/repeated/in/the/comment/card.rs".into(),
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
fn empty_comment_card_has_a_complete_frame_three_input_rows_and_placeholder() {
    let (rows, cursor) = note_editor_projection(&editor(""), 80, 20);
    assert_eq!(rows.len(), 5);
    assert_eq!(cursor, 1);
    assert!(rows.iter().all(|row| row.width() == 80));
    let contents = text(&rows);
    assert!(contents.contains("Comment on line 3"));
    assert!(contents.contains("Write a comment…"));
    assert!(contents.contains("Enter save · Shift-Enter newline · Esc cancel"));
    assert!(!contents.contains("very/long/path"));
    assert!(contents.lines().next().unwrap().starts_with("  ╭"));
    assert!(contents.lines().last().unwrap().ends_with('╯'));
    assert_eq!(
        contents
            .lines()
            .filter(|line| line.starts_with("  │"))
            .count(),
        3
    );

    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 8)).unwrap();
    terminal
        .draw(|frame| frame.render_widget(Paragraph::new(rows.clone()), frame.area()))
        .unwrap();
    let buffer = terminal.backend().buffer();
    for y in 0..5 {
        for x in 2..80 {
            if buffer[(x, y)].symbol() == "▏" {
                assert_eq!(buffer[(x, y)].bg, Color::Cyan);
            } else {
                assert_eq!(buffer[(x, y)].bg, Color::Reset);
            }
        }
    }
    assert_eq!(buffer[(2, 0)].fg, Color::Cyan);
    assert_eq!(buffer[(79, 4)].fg, Color::Cyan);
}

#[test]
fn comment_cards_fit_tiny_panes_unicode_and_wide_terminals() {
    for width in [0, 1, 2, 3, 4, 5, 8, 12, 20, 40, 80, 200] {
        for height in [0, 1, 2, 3, 4, 6, 8, 20] {
            let (rows, cursor) = note_editor_projection(&editor("界é\nsecond line"), width, height);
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
            assert!(
                rows[cursor_row]
                    .spans
                    .iter()
                    .any(|span| span.content == "▏" && span.style.bg == Some(Color::Cyan))
            );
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
            path: "do/not/repeat/me.rs".into(),
        },
        anchor: None,
        stale: true,
    };
    let rows = note_lines(&note, 80, 20);
    let contents = text(&rows);
    assert!(contents.contains("Stale · Comment on this file"));
    assert!(contents.contains("second line should remain visible"));
    assert!(!contents.contains("do/not/repeat"));
    assert!(rows.iter().all(|row| row.width() == 80));
    assert_eq!(rows[0].spans[1].style.fg, Some(COMMENT_SAVED_BORDER));
    assert!(
        rows[0]
            .spans
            .iter()
            .any(|span| span.content.contains("Stale") && span.style.fg == Some(Color::Yellow))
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
                && span.style.fg == Some(Color::LightRed))
    );
    assert!(text(&rows).lines().last().unwrap().starts_with("  ╰"));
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
                contents.contains('╭'),
                "missing top at {height} rows, cursor {position}"
            );
            assert!(
                contents.contains('╯'),
                "missing bottom at {height} rows, cursor {position}"
            );
            assert!(contents.contains('▏'));
        }
    }
}
