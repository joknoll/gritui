//! Repository-relative byte paths and the rows exposed by their current expansion.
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
    visible: Vec<usize>,
    selected: usize,
    collapsed: HashSet<Vec<u8>>,
    file_count: usize,
}

struct Node<T> {
    // Directory paths include their final slash, so preorder is bytewise Git order.
    path: Vec<u8>,
    label_start: usize,
    depth: usize,
    parent: Option<usize>,
    kind: Kind<T>,
}

enum Kind<T> {
    File(T),
    Directory { end: usize },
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
            visible: Vec::new(),
            selected: 0,
            collapsed: HashSet::new(),
            file_count: 0,
        }
    }
}

impl<T> Tree<T> {
    pub(crate) fn replace(
        &mut self,
        entries: impl IntoIterator<Item = (Vec<u8>, T)>,
        initial: Expansion,
    ) {
        // The visible index is the fallback if the previous path was removed.
        let previous = self
            .selected_node()
            .map(|node| (node.path.clone(), matches!(node.kind, Kind::File(_))));
        let first = self.nodes.is_empty();
        let old_nodes = mem::take(&mut self.nodes);
        let mut entries: Vec<_> = entries.into_iter().collect();
        entries.sort_by(|(a, _), (b, _)| a.cmp(b));
        self.file_count = entries.len();
        self.nodes = build_nodes(entries, old_nodes);
        if first && matches!(initial, Expansion::Collapsed) {
            self.collapsed = self
                .nodes
                .iter()
                .filter(|node| matches!(node.kind, Kind::Directory { .. }))
                .map(|node| node.path.clone())
                .collect();
        }
        self.rebuild_visible();
        if let Some((path, file)) = previous
            && !self
                .selected_node()
                .is_some_and(|node| node.path == path && matches!(node.kind, Kind::File(_)) == file)
        {
            if file {
                self.select_file(&path);
            } else {
                let directory = self.nodes_at(&path).find_map(|(id, node)| {
                    matches!(node.kind, Kind::Directory { .. }).then_some(id)
                });
                if let Some(index) = directory.and_then(|id| self.visible.binary_search(&id).ok()) {
                    self.selected = index;
                }
            }
        }
    }

    pub(crate) const fn file_count(&self) -> usize {
        self.file_count
    }

    pub(crate) const fn selection(&self) -> (usize, usize) {
        (self.selected, self.visible.len())
    }

    pub(crate) fn rows(&self, start: usize, height: usize) -> impl Iterator<Item = Row<'_, T>> {
        self.visible
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .filter_map(move |(index, &id)| {
                let node = self.nodes.get(id)?;
                Some(Row {
                    label: node.label(),
                    depth: node.depth,
                    selected: self.selected == index,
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
        matches!(node.kind, Kind::Directory { .. }).then(|| without_final_slash(&node.path))
    }

    pub(crate) fn contains_file(&self, path: &[u8]) -> bool {
        self.find_file(path).is_some()
    }

    pub(crate) fn select_file(&mut self, path: &[u8]) {
        let Some(id) = self.find_file(path) else {
            return;
        };
        let mut parent = self.nodes.get(id).and_then(|node| node.parent);
        let mut revealed = false;
        while let Some(node) = parent.and_then(|id| self.nodes.get(id)) {
            revealed |= open_directory(node, &mut self.collapsed);
            parent = node.parent;
        }
        if revealed {
            self.rebuild_visible();
        }
        if let Ok(index) = self.visible.binary_search(&id) {
            self.selected = index;
        }
    }

    pub(crate) fn move_selection(&mut self, movement: MoveSelection) -> bool {
        let Some(node) = self
            .visible
            .get(self.selected)
            .and_then(|&id| self.nodes.get(id))
        else {
            return false;
        };
        let before = self.selected;
        let last = self.visible.len().saturating_sub(1);
        let next = match movement {
            MoveSelection::Up => before.saturating_sub(1),
            MoveSelection::Down => before.saturating_add(1),
            MoveSelection::Top => 0,
            MoveSelection::End => last,
            // A page overlaps its neighboring page by one row.
            MoveSelection::PageUp(height) => before.saturating_sub(height.saturating_sub(1)),
            MoveSelection::PageDown(height) => before.saturating_add(height.saturating_sub(1)),
            MoveSelection::Left
                if matches!(node.kind, Kind::Directory { .. })
                    && !directory_closed(node, &self.collapsed) =>
            {
                self.collapsed.insert(node.path.clone());
                self.rebuild_visible();
                return true;
            }
            MoveSelection::Left => node
                .parent
                .and_then(|parent| self.visible.binary_search(&parent).ok())
                .unwrap_or(before),
            MoveSelection::Right if matches!(node.kind, Kind::Directory { .. }) => {
                if open_directory(node, &mut self.collapsed) {
                    self.rebuild_visible();
                    return true;
                }
                before.saturating_add(1)
            }
            MoveSelection::Right => before,
        };
        self.selected = next.min(last);
        before != self.selected
    }

    fn selected_node(&self) -> Option<&Node<T>> {
        self.visible
            .get(self.selected)
            .and_then(|&id| self.nodes.get(id))
    }

    fn find_file(&self, path: &[u8]) -> Option<usize> {
        self.nodes_at(path)
            .find_map(|(id, node)| matches!(node.kind, Kind::File(_)).then_some(id))
    }

    fn nodes_at<'a>(&'a self, path: &'a [u8]) -> impl Iterator<Item = (usize, &'a Node<T>)> {
        let id = self
            .nodes
            .partition_point(|node| node.path.as_slice() < path);
        self.nodes
            .iter()
            .enumerate()
            .skip(id)
            .take_while(move |(_, node)| node.path == path)
    }

    fn rebuild_visible(&mut self) {
        self.visible.clear();
        let mut id = 0;
        while let Some(node) = self.nodes.get(id) {
            self.visible.push(id);
            id = match node.kind {
                Kind::Directory { end } if directory_closed(node, &self.collapsed) => end,
                _ => id + 1,
            };
        }
        self.selected = self.selected.min(self.visible.len().saturating_sub(1));
    }
}

impl<T> Node<T> {
    fn label(&self) -> &[u8] {
        let path = without_final_slash(&self.path);
        path.get(self.label_start..).unwrap_or(path)
    }

    fn directory_prefixes(&self) -> impl Iterator<Item = &[u8]> {
        // A collapsed path can become an intermediate component of a folded row.
        let tail = self.path.get(self.label_start..).unwrap_or_default();
        tail.iter().enumerate().filter_map(|(i, &byte)| {
            if byte == b'/' {
                self.path.get(..self.label_start + i + 1)
            } else {
                None
            }
        })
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

fn build_nodes<T>(entries: Vec<(Vec<u8>, T)>, mut nodes: Vec<Node<T>>) -> Vec<Node<T>> {
    nodes.clear();
    nodes.reserve(entries.len());
    let mut entries = entries.into_iter();
    // Open directories close when the iterator reaches the end of their input range.
    let mut open: Vec<(usize, usize)> = Vec::new();
    loop {
        while let Some(&(id, remaining)) = open.last() {
            if entries.len() > remaining {
                break;
            }
            let end = nodes.len();
            if let Some(node) = nodes.get_mut(id) {
                node.kind = Kind::Directory { end };
            }
            let _ = open.pop();
        }
        let parent = open.last().map(|&(id, _)| id);
        let label_start = parent
            .and_then(|id| nodes.get(id))
            .map_or(0, |node| node.path.len());
        let depth = open.len();
        if let Some((path, count)) = directory_span(entries.as_slice(), label_start) {
            open.push((nodes.len(), entries.len() - count));
            nodes.push(Node {
                path: path.to_vec(),
                label_start,
                depth,
                parent,
                kind: Kind::Directory { end: 0 },
            });
        } else if let Some((path, value)) = entries.next() {
            nodes.push(Node {
                path,
                label_start,
                depth,
                parent,
                kind: Kind::File(value),
            });
        } else {
            return nodes;
        }
    }
}

fn directory_span<T>(entries: &[(Vec<u8>, T)], from: usize) -> Option<(&[u8], usize)> {
    let (first, _) = entries.first()?;
    // A final slash on an input leaf is a Status marker, not a subtree.
    let first = without_final_slash(first);
    let slash = first.get(from..)?.iter().position(|&byte| byte == b'/')?;
    let head = first.get(..from + slash + 1)?;
    let count = entries.partition_point(|(path, _)| path.starts_with(head));
    let (last, _) = entries.get(count.checked_sub(1)?)?;
    // Everything between the endpoints shares their prefix. Fold through the last
    // shared slash, but never include a leaf or its trailing Status marker.
    let rest = first
        .get(head.len()..)?
        .iter()
        .zip(without_final_slash(last).get(head.len()..)?);
    let end = rest
        .enumerate()
        .take_while(|(_, (a, b))| a == b)
        .filter_map(|(i, (&byte, _))| (byte == b'/').then_some(head.len() + i + 1))
        .last()
        .unwrap_or(head.len());
    Some((first.get(..end)?, count))
}

fn without_final_slash(path: &[u8]) -> &[u8] {
    path.strip_suffix(b"/").unwrap_or(path)
}

#[cfg(test)]
mod tests;
