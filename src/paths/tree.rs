//! Repository-relative byte paths and the rows exposed by their current expansion.
mod natural;

use natural::NaturalSiblings;
use std::{collections::HashSet, mem};

#[derive(Clone, Copy)]
pub(crate) enum MoveSelection {
    Up,
    Down,
    Left,
    Right,
    Top,
    End,
    PageUp(usize),
    PageDown(usize),
}

#[derive(Clone, Copy)]
pub(crate) enum Expansion {
    Expanded,
    Collapsed,
}

pub(crate) struct Tree<T> {
    nodes: Vec<Node<T>>,
    natural_siblings: Option<NaturalSiblings>,
    visible: VisibleRows,
    collapsed: HashSet<Vec<u8>>,
    file_count: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct NodeId(usize);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct RowIndex(usize);

#[derive(Default)]
struct VisibleRows {
    nodes: Vec<NodeId>,
    selected: Option<RowIndex>,
}

struct Node<T> {
    // Directory paths include their final slash, so preorder is bytewise Git order.
    path: Vec<u8>,
    label_start: usize,
    depth: usize,
    parent: Option<NodeId>,
    kind: Kind<T>,
}

enum Kind<T> {
    File(T),
    Directory { after_subtree: Option<NodeId> },
}

pub(crate) struct Row<'a, T> {
    pub(crate) label: &'a [u8],
    pub(crate) depth: usize,
    pub(crate) selected: bool,
    pub(crate) kind: RowKind<'a, T>,
}

pub(crate) enum RowKind<'a, T> {
    File(&'a T),
    Directory { collapsed: bool },
}

impl<T> Default for Tree<T> {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            natural_siblings: None,
            visible: VisibleRows::default(),
            collapsed: HashSet::new(),
            file_count: 0,
        }
    }
}

impl<T> Tree<T> {
    /// Browse directories first, with natural names within each sibling group.
    pub(crate) fn with_natural_order() -> Self {
        Self {
            natural_siblings: Some(NaturalSiblings::default()),
            ..Self::default()
        }
    }

    pub(crate) fn replace(
        &mut self,
        entries: impl IntoIterator<Item = (Vec<u8>, T)>,
        initial: Expansion,
    ) {
        // The visible index is the fallback if the previous path was removed.
        let previous = self
            .selected_node()
            .map(|node| (node.path.clone(), node.is_directory()));
        let first = self.nodes.is_empty();
        let old_nodes = mem::take(&mut self.nodes);
        let mut entries: Vec<_> = entries.into_iter().collect();
        entries.sort_by(|(a, _), (b, _)| a.cmp(b));
        self.file_count = entries.len();
        self.nodes = build_nodes(entries, old_nodes);
        if let Some(siblings) = &mut self.natural_siblings {
            siblings.replace(&self.nodes);
        }
        if first && matches!(initial, Expansion::Collapsed) {
            self.collapsed = self
                .nodes
                .iter()
                .filter(|node| node.is_directory())
                .map(|node| node.path.clone())
                .collect();
        }
        self.rebuild_visible();
        if let Some((path, directory)) = previous
            && !self
                .selected_node()
                .is_some_and(|node| node.path == path && node.is_directory() == directory)
        {
            if directory {
                let id = self
                    .nodes_at(&path)
                    .find_map(|(id, node)| node.is_directory().then_some(id));
                if let Some(id) = id {
                    self.select_visible(id);
                }
            } else {
                self.select_file(&path);
            }
        }
    }

    pub(crate) const fn file_count(&self) -> usize {
        self.file_count
    }

    pub(crate) const fn selection(&self) -> (usize, usize) {
        self.visible.selection()
    }

    pub(crate) fn rows(&self, start: usize, height: usize) -> impl Iterator<Item = Row<'_, T>> {
        self.visible
            .window(RowIndex(start), height)
            .filter_map(move |(id, selected)| {
                let node = self.nodes.get(id.0)?;
                Some(Row {
                    label: node.label(),
                    depth: node.depth,
                    selected,
                    kind: match &node.kind {
                        Kind::File(value) => RowKind::File(value),
                        Kind::Directory { .. } => RowKind::Directory {
                            collapsed: directory_closed(node, &self.collapsed),
                        },
                    },
                })
            })
    }

    pub(crate) fn selected_file(&self) -> Option<(&[u8], &T)> {
        let node = self.selected_node()?;
        match &node.kind {
            Kind::File(value) => Some((&node.path, value)),
            Kind::Directory { .. } => None,
        }
    }

    pub(crate) fn selected_directory(&self) -> Option<&[u8]> {
        let node = self.selected_node()?;
        node.is_directory().then(|| without_final_slash(&node.path))
    }

    /// All file paths in Git order, regardless of directory expansion.
    pub(crate) fn file_paths(&self) -> impl Iterator<Item = &[u8]> {
        self.nodes
            .iter()
            .filter(|node| !node.is_directory())
            .map(|node| node.path.as_slice())
    }

    pub(crate) fn contains_file(&self, path: &[u8]) -> bool {
        self.find_file(path).is_some()
    }

    pub(crate) fn select_file(&mut self, path: &[u8]) {
        let Some((id, node)) = self.find_file(path) else {
            return;
        };
        let mut parent = node.parent;
        let mut revealed = false;
        while let Some(node) = parent.and_then(|id| self.nodes.get(id.0)) {
            revealed |= open_directory(node, &mut self.collapsed);
            parent = node.parent;
        }
        if revealed {
            self.rebuild_visible();
        }
        self.select_visible(id);
    }

    pub(crate) fn move_selection(&mut self, movement: MoveSelection) -> bool {
        match movement {
            MoveSelection::Up => self.visible.move_up(1),
            MoveSelection::Down => self.visible.move_down(1),
            MoveSelection::Top => self.visible.move_cursor(|_, _| RowIndex::FIRST),
            MoveSelection::End => self.visible.move_cursor(|_, last| last),
            // A page overlaps its neighboring page by one row.
            MoveSelection::PageUp(height) => height
                .checked_sub(1)
                .is_some_and(|step| self.visible.move_up(step)),
            MoveSelection::PageDown(height) => height
                .checked_sub(1)
                .is_some_and(|step| self.visible.move_down(step)),
            MoveSelection::Left => self.move_left(),
            MoveSelection::Right => self.move_right(),
        }
    }

    fn move_left(&mut self) -> bool {
        let Some(node) = self.selected_node() else {
            return false;
        };
        if node.is_directory() && !directory_closed(node, &self.collapsed) {
            let path = node.path.clone();
            self.collapsed.insert(path);
            self.rebuild_visible();
            return true;
        }
        let parent = node.parent;
        parent.is_some_and(|id| self.select_visible(id))
    }

    fn move_right(&mut self) -> bool {
        let Some(node) = self.visible.selected_node(&self.nodes) else {
            return false;
        };
        if !node.is_directory() {
            return false;
        }
        if open_directory(node, &mut self.collapsed) {
            self.rebuild_visible();
            return true;
        }
        self.visible.move_down(1)
    }

    fn selected_node(&self) -> Option<&Node<T>> {
        self.visible.selected_node(&self.nodes)
    }

    fn find_file(&self, path: &[u8]) -> Option<(NodeId, &Node<T>)> {
        self.nodes_at(path)
            .find(|(_, node)| matches!(node.kind, Kind::File(_)))
    }

    fn nodes_at<'a>(&'a self, path: &[u8]) -> impl Iterator<Item = (NodeId, &'a Node<T>)> {
        let start = self
            .nodes
            .partition_point(|node| node.path.as_slice() < path);
        self.nodes
            .iter()
            .enumerate()
            .skip(start)
            .take_while(move |(_, node)| node.path == path)
            .map(|(index, node)| (NodeId(index), node))
    }

    fn select_visible(&mut self, id: NodeId) -> bool {
        let rows = &self.visible.nodes;
        let index = if self.natural_siblings.is_some() {
            rows.iter().position(|&node| node == id)
        } else {
            rows.binary_search(&id).ok()
        };
        index.is_some_and(|index| self.visible.set_selection(RowIndex(index)))
    }

    fn rebuild_visible(&mut self) {
        if let Some(siblings) = &self.natural_siblings {
            self.visible
                .replace(siblings.visible(&self.nodes, &self.collapsed));
        } else {
            self.visible
                .replace(git_order_rows(&self.nodes, &self.collapsed));
        }
    }
}

fn git_order_rows<'a, T>(
    nodes: &'a [Node<T>],
    collapsed: &'a HashSet<Vec<u8>>,
) -> impl Iterator<Item = NodeId> + 'a {
    let mut next = Some(NodeId(0));
    std::iter::from_fn(move || {
        let id = next?;
        let node = nodes.get(id.0)?;
        next = match node.kind {
            Kind::Directory { after_subtree } if directory_closed(node, collapsed) => after_subtree,
            Kind::Directory { .. } | Kind::File(_) => id.0.checked_add(1).map(NodeId),
        };
        Some(id)
    })
}

impl RowIndex {
    const FIRST: Self = Self(0);
}

impl VisibleRows {
    const fn selection(&self) -> (usize, usize) {
        let index = match self.selected {
            Some(index) => index.0,
            None => 0,
        };
        (index, self.nodes.len())
    }

    fn window(&self, start: RowIndex, height: usize) -> impl Iterator<Item = (NodeId, bool)> + '_ {
        self.nodes
            .iter()
            .copied()
            .enumerate()
            .skip(start.0)
            .take(height)
            .map(|(index, id)| (id, self.selected == Some(RowIndex(index))))
    }

    fn selected_node<'a, T>(&self, nodes: &'a [Node<T>]) -> Option<&'a Node<T>> {
        let id = self.nodes.get(self.selected?.0)?;
        nodes.get(id.0)
    }

    fn replace(&mut self, nodes: impl Iterator<Item = NodeId>) {
        self.nodes.clear();
        self.nodes.extend(nodes);
        // If a path disappeared, keep its old visual position within the new list.
        let preferred = self.selected.unwrap_or(RowIndex::FIRST);
        self.selected = self.last_index().map(|last| preferred.min(last));
    }

    fn move_up(&mut self, count: usize) -> bool {
        self.move_cursor(|index, _| index.0.checked_sub(count).map_or(RowIndex::FIRST, RowIndex))
    }

    fn move_down(&mut self, count: usize) -> bool {
        self.move_cursor(|index, last| {
            index
                .0
                .checked_add(count)
                .map_or(last, |end| RowIndex(end).min(last))
        })
    }

    fn move_cursor(&mut self, choose: impl FnOnce(RowIndex, RowIndex) -> RowIndex) -> bool {
        let (Some(index), Some(last)) = (self.selected, self.last_index()) else {
            return false;
        };
        self.set_selection(choose(index, last))
    }

    fn last_index(&self) -> Option<RowIndex> {
        self.nodes.len().checked_sub(1).map(RowIndex)
    }

    fn set_selection(&mut self, index: RowIndex) -> bool {
        self.selected.replace(index) != Some(index)
    }
}

impl<T> Node<T> {
    const fn is_directory(&self) -> bool {
        matches!(self.kind, Kind::Directory { .. })
    }

    fn label(&self) -> &[u8] {
        let path = without_final_slash(&self.path);
        path.get(self.label_start..).unwrap_or(path)
    }

    fn directory_prefixes(&self) -> impl Iterator<Item = &[u8]> {
        // A collapsed path can become an intermediate component of a folded row.
        self.path
            .iter()
            .enumerate()
            .skip(self.label_start)
            .filter(|&(_, &byte)| byte == b'/')
            .filter_map(|(slash, _)| self.path.get(..=slash))
    }
}

fn directory_closed<T>(node: &Node<T>, collapsed: &HashSet<Vec<u8>>) -> bool {
    node.directory_prefixes()
        .any(|prefix| collapsed.contains(prefix))
}

fn open_directory<T>(node: &Node<T>, collapsed: &mut HashSet<Vec<u8>>) -> bool {
    let mut changed = false;
    for prefix in node.directory_prefixes() {
        changed |= collapsed.remove(prefix);
    }
    changed
}

struct OpenDirectory {
    id: NodeId,
    prefix_len: usize,
    remaining: usize,
}

fn build_nodes<T>(entries: Vec<(Vec<u8>, T)>, mut nodes: Vec<Node<T>>) -> Vec<Node<T>> {
    nodes.clear();
    nodes.reserve(entries.len());
    let mut entries = entries.into_iter();
    // Open directories close when the iterator reaches the end of their input range.
    let mut open: Vec<OpenDirectory> = Vec::new();
    while !entries.as_slice().is_empty() {
        let next = NodeId(nodes.len());
        while let Some(directory) = open.pop_if(|directory| entries.len() == directory.remaining) {
            if let Some(Node {
                kind: Kind::Directory { after_subtree },
                ..
            }) = nodes.get_mut(directory.id.0)
            {
                *after_subtree = Some(next);
            }
        }
        let parent = open.last().map(|directory| directory.id);
        let label_start = open.last().map_or(0, |directory| directory.prefix_len);
        let depth = open.len();
        if let Some((path, remaining)) = directory_span(entries.as_slice(), label_start) {
            open.push(OpenDirectory {
                id: next,
                prefix_len: path.len(),
                remaining,
            });
            nodes.push(Node {
                path: path.to_vec(),
                label_start,
                depth,
                parent,
                // No jump target is needed if this subtree ends the tree.
                kind: Kind::Directory {
                    after_subtree: None,
                },
            });
        } else if let Some((path, value)) = entries.next() {
            nodes.push(Node {
                path,
                label_start,
                depth,
                parent,
                kind: Kind::File(value),
            });
        }
    }
    nodes
}

fn directory_span<T>(entries: &[(Vec<u8>, T)], from: usize) -> Option<(&[u8], usize)> {
    let (first, _) = entries.first()?;
    // A final slash on an input leaf is a Status marker, not a subtree.
    let first = without_final_slash(first);
    let (slash, _) = first
        .iter()
        .enumerate()
        .skip(from)
        .find(|&(_, &byte)| byte == b'/')?;
    let head = first.get(..=slash)?;
    let count = entries.partition_point(|(path, _)| path.starts_with(head));
    let (matching, rest) = entries.split_at_checked(count)?;
    let (last, _) = matching.last()?;
    // Everything between the endpoints shares their prefix. Fold through the last
    // shared slash, but never include a leaf or its trailing Status marker.
    let end = first
        .iter()
        .zip(without_final_slash(last))
        .enumerate()
        .skip(head.len())
        .take_while(|(_, (a, b))| a == b)
        .filter(|&(_, (&byte, _))| byte == b'/')
        .last()
        .map_or(slash, |(index, _)| index);
    Some((first.get(..=end)?, rest.len()))
}

fn without_final_slash(path: &[u8]) -> &[u8] {
    path.strip_suffix(b"/").unwrap_or(path)
}

#[cfg(test)]
mod tests;
