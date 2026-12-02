#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct GraphCommit<'a> {
    pub(in crate::app) id: &'a str,
    pub(in crate::app) parents: &'a [String],
}

#[derive(Clone, Debug, PartialEq, Eq)]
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

#[derive(Default)]
pub(in crate::app) struct Graph {
    lanes: Vec<Option<String>>,
}

impl Graph {
    pub(in crate::app) fn append<'a>(
        &mut self,
        commits: impl IntoIterator<Item = GraphCommit<'a>>,
    ) -> Vec<GraphRow> {
        commits
            .into_iter()
            .map(|commit| self.push(commit))
            .collect()
    }

    fn push(&mut self, commit: GraphCommit<'_>) -> GraphRow {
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
        GraphRow { cells, lane }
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
