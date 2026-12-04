use super::{Pane, fit, list_row, tree_lines, viewport_start};
use crate::paths::{Expansion, Tree};
use ratatui::{Terminal, backend::TestBackend, layout::Rect, text::Span};

#[test]
fn truncation_respects_display_width_and_sanitizes_controls() {
    assert_eq!(fit("a界xyz", 4), "a界…");
    assert_eq!(fit("a\nb", 3), "a b");
    assert_eq!(fit("hello", 0), "");
}

#[test]
fn viewport_projection_stays_bounded() {
    assert_eq!(viewport_start(500, 1_000, 20), 490);
    assert_eq!(viewport_start(999, 1_000, 20), 980);
}

#[test]
fn pane_title_marks_focus_and_leaves_the_rest_for_the_body() {
    let mut terminal = Terminal::new(TestBackend::new(30, 3)).unwrap();
    let mut body = Rect::default();
    terminal
        .draw(|frame| {
            body = Pane::new("Unstaged", true)
                .detail("2")
                .right("staged")
                .render(frame, frame.area());
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let title: String = (0..30).map(|x| buffer[(x, 0)].symbol()).collect();
    assert_eq!(title, "› Unstaged 2            staged");
    assert_eq!(buffer[(0, 0)].fg, crate::app::style::palette().accent);
    assert_eq!(body, Rect::new(0, 1, 30, 2));
}

#[test]
fn selected_rows_fill_their_width_and_trees_nest_under_directories() {
    let row = list_row(vec![Span::raw("x")], 10, true);
    assert_eq!(row.width(), 10);
    assert_eq!(row.style.bg, crate::app::style::selected().bg);
    assert_eq!(list_row(vec![Span::raw("x")], 10, false).width(), 3);

    let mut tree = Tree::default();
    tree.replace(
        [(b"src/main.rs".to_vec(), 'M'), (b"top.txt".to_vec(), 'A')],
        Expansion::Expanded,
    );
    let rows = tree_lines(&tree, 5, 20, true, |&letter| Span::raw(letter.to_string()))
        .iter()
        .map(|line| line.to_string().trim_end().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(rows, ["  ▾ src/", "    M main.rs", "  A top.txt"]);
}

#[test]
fn stacked_panes_are_ruled_and_join_the_column_rule() {
    use ratatui::layout::Constraint;
    let mut terminal = Terminal::new(TestBackend::new(12, 5)).unwrap();
    let mut panes = [Rect::default(); 2];
    terminal
        .draw(|frame| {
            let [left, _] = super::columns(
                frame,
                frame.area(),
                [Constraint::Length(5), Constraint::Min(1)],
            );
            panes = super::stack(frame, left, [Constraint::Length(2), Constraint::Min(1)]);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let row: String = (0..12).map(|x| buffer[(x, 2)].symbol()).collect();
    assert_eq!(row, "──────┤     ");
    assert_eq!(panes, [Rect::new(0, 0, 5, 2), Rect::new(0, 3, 5, 2)]);
}
