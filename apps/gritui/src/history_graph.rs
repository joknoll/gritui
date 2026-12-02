#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Commit<'a> {
    pub id: &'a str,
    pub parents: &'a [String],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub cells: Vec<char>,
    pub lane: usize,
}

impl Row {
    #[cfg(test)]
    fn text(&self) -> String {
        self.cells.iter().collect()
    }
}

#[derive(Default)]
pub struct Graph {
    lanes: Vec<Option<String>>,
}

impl Graph {
    pub fn append<'a>(&mut self, commits: impl IntoIterator<Item = Commit<'a>>) -> Vec<Row> {
        commits
            .into_iter()
            .map(|commit| self.push(commit))
            .collect()
    }

    fn push(&mut self, commit: Commit<'_>) -> Row {
        let lanes = &mut self.lanes;
        let lane = lanes
            .iter()
            .position(|id| id.as_deref() == Some(commit.id))
            .unwrap_or_else(|| {
                let lane = lanes
                    .iter()
                    .position(Option::is_none)
                    .unwrap_or(lanes.len());
                if lane == lanes.len() {
                    lanes.push(Some(commit.id.to_owned()));
                } else {
                    lanes[lane] = Some(commit.id.to_owned());
                }
                lane
            });
        let mut cells = vec![' '; lanes.len().saturating_mul(2).saturating_sub(1)];
        for (index, id) in lanes.iter().enumerate() {
            if id.is_some() {
                cells[index * 2] = '│';
            }
        }
        cells[lane * 2] = if commit.parents.len() > 1 {
            '◆'
        } else {
            '●'
        };

        match commit.parents {
            [] => lanes[lane] = None,
            [parent] => assign_parent(lanes, &mut cells, lane, parent),
            [first, second, rest @ ..] => {
                // TODO: render every octopus parent instead of projecting only the first two.
                let _ = rest;
                assign_parent(lanes, &mut cells, lane, first);
                if let Some(target) = find(lanes, second) {
                    connect(&mut cells, lane, target);
                } else {
                    let target = first_free_after(lanes, lane);
                    if target == lanes.len() {
                        lanes.push(Some(second.clone()));
                    } else {
                        lanes[target] = Some(second.clone());
                    }
                    connect(&mut cells, lane, target);
                }
            }
        }
        trim_empty_tail(lanes);
        Row { cells, lane }
    }
}

fn find(lanes: &[Option<String>], id: &str) -> Option<usize> {
    lanes.iter().position(|lane| lane.as_deref() == Some(id))
}

fn assign_parent(lanes: &mut [Option<String>], cells: &mut Vec<char>, lane: usize, parent: &str) {
    if let Some(target) = find(lanes, parent).filter(|target| *target != lane) {
        connect(cells, lane, target);
        lanes[lane] = None;
    } else {
        lanes[lane] = Some(parent.to_owned());
    }
}

fn first_free_after(lanes: &[Option<String>], lane: usize) -> usize {
    (lane + 1..lanes.len())
        .find(|index| lanes[*index].is_none())
        .unwrap_or(lanes.len())
}

fn connect(cells: &mut Vec<char>, from: usize, to: usize) {
    let start = from.min(to) * 2;
    let end = from.max(to) * 2;
    if cells.len() <= end {
        cells.resize(end + 1, ' ');
    }
    for cell in &mut cells[start + 1..end] {
        *cell = match *cell {
            '│' | '┼' => '┼',
            '╭' | '╮' | '┬' => '┬',
            _ => '─',
        };
    }
    cells[to * 2] = if to < from { '╭' } else { '╮' };
}

fn trim_empty_tail(lanes: &mut Vec<Option<String>>) {
    while lanes.last().is_some_and(Option::is_none) {
        lanes.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(commits: &[(&str, &[&str])]) -> Vec<Row> {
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
                .map(|((id, _), parents)| Commit { id, parents }),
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
            .map(|(id, parents)| Commit { id, parents })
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
            .map(|(id, parents)| Commit { id, parents })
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
