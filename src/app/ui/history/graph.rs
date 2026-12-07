//! Draw one graph cell per column. A classic terminal cannot overlay a rail and a commit dot.
use crate::app::history::graph::{Branches, Crossing, GraphCell, GraphRow, Side};
use crate::app::ui::style::Palette;
use ratatui::{style::Style, text::Span};

pub(in crate::app) fn graph_spans(
    row: &GraphRow,
    width: usize,
    connected: bool,
    palette: &Palette,
) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let node_column = row.lane.checked_mul(2);
    let merge = node_column
        .and_then(|column| row.cells.get(column))
        .is_some_and(|cell| matches!(cell, GraphCell::Commit { merge: true, .. }));
    // If the actual node is clipped, show a detached marker, not a fabricated connection.
    let marker = classic_marker(merge);
    let lane = row.lane.checked_rem(palette.lanes.len());
    let node_color = lane
        .and_then(|index| palette.lanes.get(index))
        .copied()
        .unwrap_or(palette.accent);
    let node_style = Style::default().fg(node_color);
    let connector_style = palette.muted();
    let overflow = row.cells.len() > width;
    let visible = if overflow {
        let Some(visible @ 1..) = width.checked_sub(2) else {
            let mut spans = vec![Span::styled(marker.to_string(), node_style)];
            if width == 2 {
                spans.push(Span::styled("…", connector_style));
            }
            return spans;
        };
        visible
    } else {
        row.cells.len()
    };
    let mut spans = row
        .cells
        .iter()
        .take(visible)
        .map(|&cell| {
            let symbol = if connected {
                branch_glyph(cell)
            } else {
                classic_glyph(cell)
            };
            let style = if matches!(cell, GraphCell::Commit { .. }) {
                node_style
            } else {
                connector_style
            };
            Span::styled(symbol.to_string(), style)
        })
        .collect::<Vec<_>>();
    if overflow {
        spans.push(Span::styled("…", connector_style));
        let clipped_node = if node_column.is_none_or(|column| column >= visible) {
            marker
        } else {
            ' '
        };
        spans.push(Span::styled(clipped_node.to_string(), node_style));
    } else if let Some(padding @ 1..) = width.checked_sub(visible) {
        spans.push(Span::raw(" ".repeat(padding)));
    }
    spans
}

const fn classic_marker(merge: bool) -> char {
    if merge { '◆' } else { '●' }
}

const fn classic_glyph(cell: GraphCell) -> char {
    match cell {
        GraphCell::Empty => ' ',
        GraphCell::Horizontal => '─',
        GraphCell::Vertical { crossed: false } => '│',
        GraphCell::Vertical { crossed: true } => '┼',
        GraphCell::Bend {
            crossing: Crossing::SecondParent,
            ..
        } => '┬',
        GraphCell::Bend {
            from: Side::Left, ..
        } => '╮',
        GraphCell::Bend {
            from: Side::Right, ..
        } => '╭',
        GraphCell::Commit { merge, .. } => classic_marker(merge),
    }
}

// Kitty's branch-drawing range (U+F5D0–U+F60D), also supported by Ghostty.
// A through crossing hides the horizontal stroke *in this cell*. The neighbouring
// horizontal strokes make it read as passing behind the vertical rail, not joining it.
fn branch_glyph(cell: GraphCell) -> char {
    match cell {
        GraphCell::Empty => ' ',
        GraphCell::Horizontal => '\u{f5d0}',
        GraphCell::Vertical { .. } => '\u{f5d1}',
        GraphCell::Bend {
            from,
            incoming,
            crossing,
        } => match (from, incoming, crossing != Crossing::None) {
            (Side::Right, true, _) => '\u{f5db}',
            (Side::Left, true, _) => '\u{f5de}',
            (Side::Right, false, false) => '\u{f5d6}',
            (Side::Left, false, false) => '\u{f5d7}',
            (Side::Right, false, true) => '\u{f5e1}',
            (Side::Left, false, true) => '\u{f5e0}',
        },
        GraphCell::Commit {
            merge,
            incoming,
            continuing,
            branches,
        } => connected_marker(merge, incoming, continuing, branches),
    }
}

fn connected_marker(merge: bool, incoming: bool, continuing: bool, branches: Branches) -> char {
    // Each filled-circle (merge) glyph is immediately followed by the hollow one.
    let filled = match (incoming, continuing, branches) {
        (false, false, Branches::None) => 0xf5ee,
        (false, false, Branches::Right) => 0xf5f0,
        (false, false, Branches::Left) => 0xf5f2,
        (false, false, Branches::Both) => 0xf5f4,
        (false, true, Branches::None) => 0xf5f6,
        (false, true, Branches::Right) => 0xf5fc,
        (false, true, Branches::Left) => 0xf5fe,
        (false, true, Branches::Both) => 0xf608,
        (true, false, Branches::None) => 0xf5f8,
        (true, false, Branches::Right) => 0xf600,
        (true, false, Branches::Left) => 0xf602,
        (true, false, Branches::Both) => 0xf60a,
        (true, true, Branches::None) => 0xf5fa,
        (true, true, Branches::Right) => 0xf604,
        (true, true, Branches::Left) => 0xf606,
        (true, true, Branches::Both) => 0xf60c,
    };
    char::from_u32(filled | u32::from(!merge)).unwrap_or_else(|| classic_marker(merge))
}

#[cfg(test)]
impl GraphRow {
    pub(in crate::app) fn text(&self) -> String {
        self.cells.iter().copied().map(classic_glyph).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::history::graph::{Graph, GraphCommit};
    use ratatui::text::Line;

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
    fn connected_nodes_use_only_the_edges_that_exist() {
        let rows = graph(&[
            ("tip", &["middle"]),
            ("middle", &["root"]),
            ("root", &[]),
            ("other", &[]),
        ]);
        let palette = Palette::for_test();
        for (row, glyph) in rows
            .iter()
            .zip(['\u{f5f7}', '\u{f5fb}', '\u{f5f9}', '\u{f5ef}'])
        {
            let line = Line::from(graph_spans(row, 1, true, &palette));
            assert_eq!(line.width(), 1);
            assert_eq!(line.to_string(), glyph.to_string());
            assert_eq!(row.text(), "●");
        }
    }

    #[test]
    fn a_crossed_lane_does_not_join_and_an_existing_parent_keeps_its_incoming_rail() {
        let rows = graph(&[
            ("merge", &["a", "b"]),
            ("other", &["c"]),
            ("a", &["c"]),
            ("b", &["root"]),
            ("c", &["root"]),
            ("root", &[]),
        ]);
        let palette = Palette::for_test();
        let merge = rows.first().expect("merge");
        let crossing = rows.get(2).expect("crossing");
        for (row, classic, connected) in [
            (merge, "◆─╮", "\u{f5fc}\u{f5d0}\u{f5d7}"),
            (
                crossing,
                "●─┼─╮",
                "\u{f601}\u{f5d0}\u{f5d1}\u{f5d0}\u{f5de}",
            ),
        ] {
            assert_eq!(row.text(), classic);
            let spans = graph_spans(row, row.cells.len(), true, &palette);
            for (index, span) in spans.iter().enumerate() {
                let expected = if index == 0 {
                    palette.lanes.first().copied()
                } else {
                    palette.muted().fg
                };
                assert_eq!(span.style.fg, expected);
            }
            let line = Line::from(spans);
            assert_eq!(line.width(), row.cells.len());
            assert_eq!(line.to_string(), connected);
        }
    }
}
