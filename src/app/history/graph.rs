#[derive(Clone, Copy)]
pub(in crate::app) struct GraphCommit<'a> {
    pub(in crate::app) id: &'a str,
    pub(in crate::app) parents: &'a [String],
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct GraphRow {
    pub(in crate::app) cells: Vec<char>,
    pub(in crate::app) lane: usize,
}

impl GraphRow {
    #[cfg(test)]
    pub(in crate::app) fn text(&self) -> String {
        self.cells.iter().collect()
    }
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
        let (source, first) = self.follow_commit(commit);
        // Octopus merges project only their first two parents.
        let second = match commit.parents {
            [_, parent, ..] => Some(
                self.find(parent)
                    .unwrap_or_else(|| self.fill_vacancy(Some(source), Some(parent.clone()))),
            ),
            [] | [_] => None,
        };
        let marker = if second.is_some() { '◆' } else { '●' };
        // A repeated parent can already continue in the source lane.
        let targets = [first, second.filter(|&target| target != source)];
        // Only the source and a newly assigned second-parent lane can have changed.
        // The commit marker and second edge supply the glyphs for those lanes.
        let cells = self
            .lanes
            .iter()
            .enumerate()
            .flat_map(|(index, slot)| {
                lane_glyphs(LaneId(index), slot.is_some(), source, marker, targets)
            })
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
    fn follow_commit(&mut self, commit: GraphCommit<'_>) -> (LaneId, Option<LaneId>) {
        let parent = commit.parents.first();
        let target = parent
            .filter(|id| id.as_str() != commit.id)
            .and_then(|id| self.find(id));
        let continuation = parent.filter(|_| target.is_none()).cloned();
        let source = if let Some((index, slot)) = self
            .lanes
            .iter_mut()
            .enumerate()
            .find(|(_, slot)| slot.as_deref() == Some(commit.id))
        {
            *slot = continuation;
            LaneId(index)
        } else {
            self.fill_vacancy(None, continuation)
        };
        (source, target)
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

fn lane_glyphs(
    lane: LaneId,
    active: bool,
    source: LaneId,
    marker: char,
    targets: [Option<LaneId>; 2],
) -> [char; 2] {
    let mut gap = ' ';
    let mut node = if lane == source {
        marker
    } else if active {
        '│'
    } else {
        ' '
    };
    // Apply the edges in parent order so an edge can cross the first edge's corner.
    for target in targets.into_iter().flatten() {
        let left = source.min(target);
        let right = source.max(target);
        if left < lane && lane <= right {
            gap = '─';
        }
        if lane == target {
            node = if target < source { '╭' } else { '╮' };
        } else if left < lane && lane < right {
            node = match node {
                '│' | '┼' => '┼',
                '╭' | '╮' | '┬' => '┬',
                _ => '─',
            };
        }
    }
    [gap, node]
}

#[cfg(test)]
mod tests {
    use super::{Graph, GraphCommit};

    #[test]
    fn repeated_parent_does_not_draw_an_edge_to_the_source_lane() {
        let parents = ["parent".into(), "parent".into()];
        let rows = Graph::default().append([
            GraphCommit {
                id: "merge",
                parents: &parents,
            },
            GraphCommit {
                id: "parent",
                parents: &[],
            },
        ]);
        assert_eq!(rows.iter().map(|row| row.lane).collect::<Vec<_>>(), [0, 0]);
        assert_eq!(
            rows.iter().map(super::GraphRow::text).collect::<Vec<_>>(),
            ["◆", "●"]
        );
    }

    #[test]
    fn octopus_projects_first_two_parents_and_preserves_crossed_corners() {
        let parents = [
            vec!["left".into(), "middle".into()],
            vec!["right".into()],
            vec!["middle".into(), "right".into(), "ignored".into()],
            vec![],
            vec![],
            vec![],
        ];
        let rows = Graph::default().append(
            ["seed", "other", "left", "ignored", "middle", "right"]
                .into_iter()
                .zip(&parents)
                .map(|(id, parents)| GraphCommit { id, parents }),
        );
        assert_eq!(
            rows.iter().map(|row| row.lane).collect::<Vec<_>>(),
            [0, 2, 0, 0, 1, 2]
        );
        assert_eq!(
            rows.iter().map(super::GraphRow::text).collect::<Vec<_>>(),
            ["◆─╮", "│ │ ●", "◆─┬─╮", "● │ │", "  ● │", "    ●"]
        );
    }
}
