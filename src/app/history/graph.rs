#[derive(Clone, Copy)]
pub(in crate::app) struct GraphCommit<'a> {
    pub(in crate::app) id: &'a str,
    pub(in crate::app) parents: &'a [String],
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct GraphRow {
    pub(in crate::app) cells: Vec<GraphCell>,
    pub(in crate::app) lane: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum GraphCell {
    Empty,
    Horizontal,
    Vertical {
        crossed: bool,
    },
    Bend {
        from: Side,
        incoming: bool,
        crossing: Crossing,
    },
    Commit {
        merge: bool,
        incoming: bool,
        continuing: bool,
        branches: Branches,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Crossing {
    None,
    FirstParent,
    SecondParent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Branches {
    None,
    Left,
    Right,
    Both,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct LaneId(usize);

#[derive(Default)]
pub(in crate::app) struct Graph {
    lanes: Vec<Option<String>>,
}

impl Graph {
    #[cfg(test)]
    pub(in crate::app) fn append<'a>(
        &mut self,
        commits: impl IntoIterator<Item = GraphCommit<'a>>,
    ) -> Vec<GraphRow> {
        commits
            .into_iter()
            .map(|commit| self.push(commit))
            .collect()
    }

    pub(super) fn push(&mut self, commit: GraphCommit<'_>) -> GraphRow {
        let (source, first, incoming) = self.follow_commit(commit);
        // Octopus merges project only their first two parents.
        let mut opened = None;
        let second = if let [_, parent, ..] = commit.parents {
            let target = self.find(parent).unwrap_or_else(|| {
                let lane = self.fill_vacancy(Some(source), Some(parent.clone()));
                opened = Some(lane);
                lane
            });
            Some(target)
        } else {
            None
        };
        let links = RowLinks {
            source,
            incoming,
            merge: second.is_some(),
            opened,
            // A repeated parent can already continue in the source lane.
            targets: [first, second.filter(|&target| target != source)],
        };
        let cells = self
            .lanes
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| links.cells_at(LaneId(index), slot.is_some()))
            .skip(1) // There is no gap before the first lane.
            .collect();
        while matches!(self.lanes.last(), Some(None)) {
            self.lanes.pop();
        }
        GraphRow {
            cells,
            lane: source.0,
        }
    }

    fn find(&self, id: &str) -> Option<LaneId> {
        self.lanes
            .iter()
            .position(|slot| slot.as_deref() == Some(id))
            .map(LaneId)
    }

    // Reuse the current lane for an unseen first parent; otherwise end it and draw a link.
    fn follow_commit(&mut self, commit: GraphCommit<'_>) -> (LaneId, Option<LaneId>, bool) {
        let parent = commit.parents.first();
        let target = parent
            .filter(|id| id.as_str() != commit.id)
            .and_then(|id| self.find(id));
        let continuation = parent.filter(|_| target.is_none()).cloned();
        let (source, incoming) = if let Some((index, slot)) = self
            .lanes
            .iter_mut()
            .enumerate()
            .find(|(_, slot)| slot.as_deref() == Some(commit.id))
        {
            *slot = continuation;
            (LaneId(index), true)
        } else {
            (self.fill_vacancy(None, continuation), false)
        };
        (source, target, incoming)
    }

    fn fill_vacancy(&mut self, after: Option<LaneId>, value: Option<String>) -> LaneId {
        for (index, slot) in self.lanes.iter_mut().enumerate() {
            let lane = LaneId(index);
            if after.is_none_or(|after| lane > after) && slot.is_none() {
                *slot = value;
                return lane;
            }
        }
        let lane = LaneId(self.lanes.len());
        self.lanes.push(value);
        lane
    }
}

struct RowLinks {
    source: LaneId,
    incoming: bool,
    merge: bool,
    opened: Option<LaneId>,
    targets: [Option<LaneId>; 2],
}

impl RowLinks {
    fn cells_at(&self, lane: LaneId, active: bool) -> [GraphCell; 2] {
        let mut gap = GraphCell::Empty;
        let mut from = None;
        let mut crossing = Crossing::None;
        for (target, edge) in self
            .targets
            .into_iter()
            .zip([Crossing::FirstParent, Crossing::SecondParent])
        {
            let Some(target) = target else { continue };
            let left = self.source.min(target);
            let right = self.source.max(target);
            if left < lane && lane <= right {
                gap = GraphCell::Horizontal;
            }
            if lane == target {
                from = Some(if target < self.source {
                    Side::Right
                } else {
                    Side::Left
                });
            } else if left < lane && lane < right {
                crossing = edge;
            }
        }
        let crossed = crossing != Crossing::None;
        let cell = if lane == self.source {
            GraphCell::Commit {
                merge: self.merge,
                incoming: self.incoming,
                continuing: active,
                branches: self.branches(),
            }
        } else if let Some(from) = from {
            GraphCell::Bend {
                from,
                incoming: self.opened != Some(lane),
                crossing,
            }
        } else if active {
            GraphCell::Vertical { crossed }
        } else if crossed {
            GraphCell::Horizontal
        } else {
            GraphCell::Empty
        };
        [gap, cell]
    }

    fn branches(&self) -> Branches {
        let mut targets = self.targets.into_iter().flatten();
        let left = targets.clone().any(|target| target < self.source);
        let right = targets.any(|target| target > self.source);
        match (left, right) {
            (false, false) => Branches::None,
            (true, false) => Branches::Left,
            (false, true) => Branches::Right,
            (true, true) => Branches::Both,
        }
    }
}

#[cfg(test)]
pub(in crate::app) mod tests {
    use super::{Graph, GraphCell, GraphCommit, GraphRow};

    fn parents(commits: &[(&str, &[&str])]) -> Vec<Vec<String>> {
        commits
            .iter()
            .map(|(_, parents)| parents.iter().map(|&id| id.to_owned()).collect())
            .collect()
    }

    /// Lay out `(id, parents)` commits, newest first, in one page.
    pub(in crate::app) fn graph(commits: &[(&str, &[&str])]) -> Vec<GraphRow> {
        let parents = parents(commits);
        Graph::default().append(
            commits
                .iter()
                .zip(&parents)
                .map(|((id, _), parents)| GraphCommit { id, parents }),
        )
    }

    fn lanes(rows: &[GraphRow]) -> Vec<usize> {
        rows.iter().map(|row| row.lane).collect()
    }

    fn text(rows: &[GraphRow]) -> Vec<String> {
        rows.iter().map(GraphRow::text).collect()
    }

    #[test]
    fn history_pages_preserve_lanes_at_every_boundary() {
        let merge: &[(&str, &[&str])] = &[
            ("m", &["a", "b"]),
            ("a", &["r"]),
            ("b", &["r"]),
            ("r", &[]),
            ("disconnected", &[]),
        ];
        let crossing: &[(&str, &[&str])] = &[
            ("merge", &["a", "b"]),
            ("other", &["c"]),
            ("a", &["c"]),
            ("b", &[]),
            ("c", &[]),
        ];
        for spec in [merge, crossing] {
            let parents = parents(spec);
            let commits = spec
                .iter()
                .zip(&parents)
                .map(|((id, _), parents)| GraphCommit { id, parents })
                .collect::<Vec<_>>();
            let expected = graph(spec);
            for boundary in 0..=commits.len() {
                let mut graph = Graph::default();
                let (before, after) = commits.split_at_checked(boundary).expect("page boundary");
                let mut rows = graph.append(before.iter().copied());
                rows.extend(graph.append(after.iter().copied()));
                assert_eq!(rows, expected);
            }
        }
    }

    #[test]
    fn linear_history_stays_in_one_lane() {
        let rows = graph(&[("c", &["b"]), ("b", &["a"]), ("a", &[])]);
        assert_eq!(lanes(&rows), [0, 0, 0]);
        assert!(rows.iter().all(|row| row.text().starts_with('●')));
        assert_eq!(lanes(&graph(&[("a", &[]), ("x", &[])])), [0, 0]);
    }

    #[test]
    fn branch_and_merge_use_stable_adjacent_lanes() {
        let rows = graph(&[("m", &["a", "b"]), ("a", &["r"]), ("b", &["r"]), ("r", &[])]);
        assert_eq!(lanes(&rows), [0, 0, 1, 0]);
        assert!(rows.first().expect("merge row").text().starts_with("◆─╮"));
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
        let crossing = rows.get(2).expect("crossing row");
        assert_eq!(crossing.text(), "●─┼─╮");
        assert_eq!(
            crossing.cells.get(2),
            Some(&GraphCell::Vertical { crossed: true })
        );
        assert_eq!(rows.get(3).map(|row| row.lane), Some(1));
    }

    #[test]
    fn repeated_parent_does_not_draw_an_edge_to_the_source_lane() {
        let rows = graph(&[("merge", &["parent", "parent"]), ("parent", &[])]);
        assert_eq!(lanes(&rows), [0, 0]);
        assert_eq!(text(&rows), ["◆", "●"]);
    }

    #[test]
    fn octopus_projects_first_two_parents_and_preserves_crossed_corners() {
        let rows = graph(&[
            ("seed", &["left", "middle"]),
            ("other", &["right"]),
            ("left", &["middle", "right", "ignored"]),
            ("ignored", &[]),
            ("middle", &[]),
            ("right", &[]),
        ]);
        assert_eq!(lanes(&rows), [0, 2, 0, 0, 1, 2]);
        assert_eq!(
            text(&rows),
            ["◆─╮", "│ │ ●", "◆─┬─╮", "● │ │", "  ● │", "    ●"]
        );
    }
}
