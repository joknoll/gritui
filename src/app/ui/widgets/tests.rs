use super::{Palette, Pane, fit, sheet, sheet_width, tree_lines, viewport_start, wrap};
use crate::paths::{Expansion, Tree};
use ratatui::{
    Terminal,
    backend::TestBackend,
    layout::{Constraint, Position, Rect},
    text::{Line, Span},
};

#[test]
fn truncation_respects_display_width_and_sanitizes_controls() {
    assert_eq!(fit("a界xyz", 4), "a界…");
    assert_eq!(fit("a\nb", 3), "a b");
    assert_eq!(fit("hello", 0), "");
    assert_eq!(fit("界x", 1), "…");
}

#[test]
fn tiny_widths_preserve_the_scalar_cutoff_for_joined_emoji() {
    assert_eq!(fit("👩‍💻abc", 2), "…");
    assert_eq!(fit("👩‍💻abc", 3), "👩\u{200d}…");
    let filename = format!("unicode-{}-tail-twenty-bytes.txt", "👩‍💻".repeat(19));
    assert_eq!(
        fit(&filename, 56),
        format!("unicode-{}👩\u{200d}…", "👩‍💻".repeat(11))
    );
    assert_eq!(fit("界xy", 2), "…");
    assert_eq!(wrap("e\u{301}界x\n", 0), ["e\u{301}", "界", "x", ""]);
    assert_eq!(wrap("👩‍💻x", 1), ["👩", "\u{200d}💻", "x"]);
}

#[test]
fn viewport_projection_stays_bounded() {
    assert_eq!(viewport_start(500, 1_000, 20), 490);
    assert_eq!(viewport_start(999, 1_000, 20), 980);
    assert_eq!(viewport_start(1, 1_000, 20), 0);
}

#[test]
fn pane_title_marks_focus_and_leaves_the_rest_for_the_body() {
    let mut terminal = Terminal::new(TestBackend::new(30, 3)).unwrap();
    let mut body = Rect::default();
    let palette = Palette::for_test();
    terminal
        .draw(|frame| {
            body = Pane::new(&palette, "Unstaged", true)
                .detail("2")
                .right("staged")
                .render(frame, frame.area());
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let title: String = (0..30)
        .map(|x| buffer[Position::new(x, 0)].symbol())
        .collect();
    assert_eq!(title, "› Unstaged 2            staged");
    assert_eq!(buffer[Position::ORIGIN].fg, palette.accent);
    assert_eq!(body, Rect::new(0, 1, 30, 2));
}

#[test]
fn sheet_margins_and_visible_rows_agree_at_tiny_sizes() {
    let palette = Palette::for_test();
    for (width, height, text_width, expected) in
        [(1, 4, 0, "    "), (5, 1, 1, "T   "), (5, 4, 1, " TB ")]
    {
        let mut terminal = Terminal::new(TestBackend::new(5, 4)).unwrap();
        let area = Rect::new(0, 0, width, height);
        assert_eq!(sheet_width(area), text_width);
        terminal
            .draw(|frame| {
                sheet(
                    &palette,
                    frame,
                    area,
                    Line::raw("Title"),
                    vec![Line::raw("Body")],
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = (0..4)
            .map(|y| buffer[Position::new(2, y)].symbol())
            .collect();
        assert_eq!(text, expected, "{area:?}");
    }
}

#[test]
fn trees_nest_under_directories() {
    let palette = Palette::for_test();
    let mut tree = Tree::default();
    tree.replace(
        [(b"src/main.rs".to_vec(), 'M'), (b"top.txt".to_vec(), 'A')],
        Expansion::Expanded,
    );
    let rows = tree_lines(&palette, &tree, 5, 20, true, |&letter| {
        Span::raw(letter.to_string())
    })
    .iter()
    .map(|line| line.to_string().trim_end().to_owned())
    .collect::<Vec<_>>();
    assert_eq!(rows, ["  ▾ src/", "    M main.rs", "  A top.txt"]);
}

#[test]
fn stacked_panes_are_ruled_and_join_the_column_rule() {
    let mut terminal = Terminal::new(TestBackend::new(12, 5)).unwrap();
    let mut panes = [Rect::default(); 2];
    let palette = Palette::for_test();
    terminal
        .draw(|frame| {
            let [left, _] = super::columns(
                &palette,
                frame,
                frame.area(),
                [Constraint::Length(5), Constraint::Min(1)],
            );
            panes = super::stack(
                &palette,
                frame,
                left,
                [Constraint::Length(2), Constraint::Min(1)],
            );
            // Too narrow for the gap: the rule must not cover either pane.
            let narrow = super::columns(
                &palette,
                frame,
                Rect::new(8, 0, 4, 1),
                [Constraint::Length(1); 2],
            );
            for cell in narrow.into_iter().flat_map(Rect::positions) {
                assert_eq!(frame.buffer_mut()[cell].symbol(), " ");
            }
            // Reaches past the right edge of the screen.
            super::stack(
                &palette,
                frame,
                Rect::new(10, 0, 4, 5),
                [Constraint::Length(2), Constraint::Min(1)],
            );
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let row: String = (0..12)
        .map(|x| buffer[Position::new(x, 2)].symbol())
        .collect();
    assert_eq!(row, "──────┤   ──");
    assert_eq!(panes, [Rect::new(0, 0, 5, 2), Rect::new(0, 3, 5, 2)]);
}
