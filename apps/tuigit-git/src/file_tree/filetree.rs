use super::{FileTreeItem, TreeItemInfo, error::Result, filetreeitems::FileTreeItems};
use std::{cell::Cell, collections::BTreeSet, path::Path};

#[derive(Copy, Clone, Debug)]
pub enum MoveSelection {
    Up,
    Down,
    Left,
    Right,
    Top,
    End,
    PageDown,
    PageUp,
}

#[derive(Clone, Copy, PartialEq)]
enum Direction {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy)]
pub struct VisualSelection {
    pub count: usize,
    pub index: usize,
}

/// wraps `FileTreeItems` as a datastore and adds selection functionality
#[derive(Default)]
pub struct FileTree {
    items: FileTreeItems,
    selection: Option<usize>,
    // caches the absolute selection translated to visual index
    visual_selection: Option<VisualSelection>,
    pub window_height: Cell<Option<usize>>,
}

impl FileTree {
    pub fn new(list: &[&Path], collapsed: &BTreeSet<&String>) -> Result<Self> {
        let mut new_self = Self {
            items: FileTreeItems::new(list, collapsed)?,
            selection: if list.is_empty() { None } else { Some(0) },
            visual_selection: None,
            window_height: None.into(),
        };
        new_self.visual_selection = new_self.calc_visual_selection();

        Ok(new_self)
    }

    pub const fn is_empty(&self) -> bool {
        self.items.tree_items.is_empty()
    }

    /// A nonzero window includes the starting visible row and up to `max_amount` following rows.
    pub fn iterate(
        &self,
        start_index_visual: usize,
        max_amount: usize,
    ) -> impl Iterator<Item = (&FileTreeItem, bool)> {
        let start = self
            .visual_index_to_absolute(start_index_visual)
            .unwrap_or_default();
        self.items
            .iterate(start, max_amount)
            .map(|(index, item)| (item, self.selection == Some(index)))
    }

    pub const fn visual_selection(&self) -> Option<&VisualSelection> {
        self.visual_selection.as_ref()
    }

    /// Returns the selected file or directory.
    pub fn selected_item(&self) -> Option<&FileTreeItem> {
        self.selection.map(|index| &self.items.tree_items[index])
    }

    /// Returns information about the selected file, or `None` for a directory.
    pub fn selected_file(&self) -> Option<&TreeItemInfo> {
        self.selected_item()
            .filter(|item| !item.kind().is_path())
            .map(FileTreeItem::info)
    }

    /// Rebuilds the tree while preserving its selection and collapsed directories.
    pub fn update(&mut self, list: &[&Path]) -> Result<()> {
        let selected = self
            .selected_item()
            .map(|item| item.info().full_path().to_owned());
        let visual_index = self.visual_selection.map(|selection| selection.index);
        let collapsed = self
            .items
            .tree_items
            .iter()
            .filter(|item| item.kind().is_path_collapsed())
            .map(|item| item.info().full_path_str().to_owned())
            .collect::<BTreeSet<_>>();
        let collapsed_refs = collapsed.iter().collect::<BTreeSet<_>>();
        let mut updated = Self::new(list, &collapsed_refs)?;
        if let Some(path) = selected {
            updated.select_file(&path);
        }
        if updated.selection.is_none()
            && let Some(index) = visual_index
        {
            let count = updated.items.iterate(0, updated.items.len()).count();
            updated.selection =
                updated.visual_index_to_absolute(index.min(count.saturating_sub(1)));
            updated.visual_selection = updated.calc_visual_selection();
        }
        *self = updated;
        Ok(())
    }

    fn selection_page_updown(&self, current_index: usize, direction: Direction) -> Option<usize> {
        let page_size = self.window_height.get().unwrap_or(0);

        if direction == Direction::Up {
            self.get_new_selection((0..=current_index).rev(), page_size)
        } else {
            self.get_new_selection(current_index..(self.items.len()), page_size)
        }
    }

    pub fn move_selection(&mut self, dir: MoveSelection) -> bool {
        self.selection.is_some_and(|selection| {
            let new_index = match dir {
                MoveSelection::Up => self.selection_updown(selection, Direction::Up),
                MoveSelection::Down => self.selection_updown(selection, Direction::Down),
                MoveSelection::Left => self.selection_left(selection),
                MoveSelection::Right => self.selection_right(selection),
                MoveSelection::Top => Some(0),
                MoveSelection::End => self.selection_end(),
                MoveSelection::PageUp => self.selection_page_updown(selection, Direction::Up),
                MoveSelection::PageDown => self.selection_page_updown(selection, Direction::Down),
            };

            if new_index.is_some_and(|i| i != selection) {
                self.selection = new_index;
                self.visual_selection = self.calc_visual_selection();
            }

            new_index.is_some()
        })
    }

    pub fn select_file(&mut self, path: &Path) {
        let new_selection = self
            .items
            .tree_items
            .iter()
            .position(|item| item.info().full_path() == path);

        if new_selection == self.selection {
            return;
        }

        self.selection = new_selection;
        if let Some(selection) = self.selection {
            self.items.show_element(selection);
        }
        self.visual_selection = self.calc_visual_selection();
    }

    fn visual_index_to_absolute(&self, visual_index: usize) -> Option<usize> {
        self.items
            .iterate(0, self.items.len())
            .enumerate()
            .find_map(
                |(i, (abs, _))| {
                    if i == visual_index { Some(abs) } else { None }
                },
            )
    }

    fn calc_visual_selection(&self) -> Option<VisualSelection> {
        self.selection.map(|selection_absolute| {
            let mut count = 0;
            let mut visual_index = 0;
            for (index, _item) in self.items.iterate(0, self.items.len()) {
                if selection_absolute == index {
                    visual_index = count;
                }

                count += 1;
            }

            VisualSelection {
                index: visual_index,
                count,
            }
        })
    }

    fn selection_end(&self) -> Option<usize> {
        let items_max = self.items.len().saturating_sub(1);

        self.get_new_selection((0..=items_max).rev(), 1)
    }

    fn get_new_selection(&self, range: impl Iterator<Item = usize>, take: usize) -> Option<usize> {
        range
            .filter(|index| self.is_visible_index(*index))
            .take(take)
            .last()
    }

    fn selection_updown(&self, current_index: usize, direction: Direction) -> Option<usize> {
        if direction == Direction::Up {
            self.get_new_selection((0..=current_index.saturating_sub(1)).rev(), 1)
        } else {
            self.get_new_selection((current_index + 1)..(self.items.len()), 1)
        }
    }

    fn select_parent(&self, current_index: usize) -> Option<usize> {
        let current_indent = self.items.tree_items[current_index].info().indent();

        let range = (0..=current_index).rev();

        range
            .filter(|index| self.is_visible_index(*index))
            .find(|index| self.items.tree_items[*index].info().indent() < current_indent)
    }

    fn selection_left(&mut self, current_index: usize) -> Option<usize> {
        let item = &mut self.items.tree_items[current_index];

        if item.kind().is_path() && !item.kind().is_path_collapsed() {
            self.items.collapse(current_index);
            return Some(current_index);
        }

        self.select_parent(current_index)
    }

    fn selection_right(&mut self, current_selection: usize) -> Option<usize> {
        let item = &mut self.items.tree_items[current_selection];

        if item.kind().is_path() {
            if item.kind().is_path_collapsed() {
                self.items.expand(current_selection);
                return Some(current_selection);
            }
            return self.selection_updown(current_selection, Direction::Down);
        }

        None
    }

    fn is_visible_index(&self, index: usize) -> bool {
        self.items
            .tree_items
            .get(index)
            .is_some_and(|item| item.info().is_visible())
    }
}

#[cfg(test)]
mod test {
    use super::{FileTree, MoveSelection};
    use std::{collections::BTreeSet, path::Path};

    #[test]
    fn test_selection() {
        let items = vec![
            Path::new("a/b"), //
        ];

        let mut tree = FileTree::new(&items, &BTreeSet::new()).unwrap();

        assert!(tree.move_selection(MoveSelection::Down));

        assert_eq!(tree.selection, Some(1));

        assert!(!tree.move_selection(MoveSelection::Down));

        assert_eq!(tree.selection, Some(1));
    }

    #[test]
    fn update_keeps_visual_position_when_selected_file_disappears() {
        let items = vec![Path::new("a"), Path::new("b"), Path::new("c")];
        let mut tree = FileTree::new(&items, &BTreeSet::new()).unwrap();
        tree.select_file(Path::new("b"));

        let updated = vec![Path::new("a"), Path::new("c")];
        tree.update(&updated).unwrap();

        assert_eq!(tree.visual_selection().unwrap().index, 1);
        assert_eq!(tree.selected_file().unwrap().full_path_str(), "c");
    }

    #[test]
    fn test_selection_skips_collapsed() {
        let items = vec![
            Path::new("a/b/c"), //
            Path::new("a/d"),   //
        ];

        //0 a/
        //1   b/
        //2     c
        //3   d

        let mut tree = FileTree::new(&items, &BTreeSet::new()).unwrap();

        tree.items.collapse(1);
        tree.selection = Some(1);

        assert!(tree.move_selection(MoveSelection::Down));

        assert_eq!(tree.selection, Some(3));
    }

    #[test]
    fn test_selection_left_collapse() {
        let items = vec![
            Path::new("a/b/c"), //
            Path::new("a/d"),   //
        ];

        //0 a/
        //1   b/
        //2     c
        //3   d

        let mut tree = FileTree::new(&items, &BTreeSet::new()).unwrap();

        tree.selection = Some(1);

        //collapses 1
        assert!(tree.move_selection(MoveSelection::Left));
        // index will not change
        assert_eq!(tree.selection, Some(1));

        assert!(tree.items.tree_items[1].kind().is_path_collapsed());
        assert!(!tree.items.tree_items[2].info().is_visible());
    }

    #[test]
    fn test_selection_left_parent() {
        let items = vec![
            Path::new("a/b/c"), //
            Path::new("a/d"),   //
        ];

        //0 a/
        //1   b/
        //2     c
        //3   d

        let mut tree = FileTree::new(&items, &BTreeSet::new()).unwrap();

        tree.selection = Some(2);

        assert!(tree.move_selection(MoveSelection::Left));
        assert_eq!(tree.selection, Some(1));

        assert!(tree.move_selection(MoveSelection::Left));
        assert_eq!(tree.selection, Some(1));

        assert!(tree.move_selection(MoveSelection::Left));
        assert_eq!(tree.selection, Some(0));
    }

    #[test]
    fn test_selection_right_expand() {
        let items = vec![
            Path::new("a/b/c"), //
            Path::new("a/d"),   //
        ];

        //0 a/
        //1   b/
        //2     c
        //3   d

        let mut tree = FileTree::new(&items, &BTreeSet::new()).unwrap();

        tree.items.collapse(1);
        tree.items.collapse(0);
        tree.selection = Some(0);

        assert!(tree.move_selection(MoveSelection::Right));
        assert_eq!(tree.selection, Some(0));
        assert!(!tree.items.tree_items[0].kind().is_path_collapsed());

        assert!(tree.move_selection(MoveSelection::Right));
        assert_eq!(tree.selection, Some(1));
        assert!(tree.items.tree_items[1].kind().is_path_collapsed());

        assert!(tree.move_selection(MoveSelection::Right));
        assert_eq!(tree.selection, Some(1));
        assert!(!tree.items.tree_items[1].kind().is_path_collapsed());
    }

    #[test]
    fn test_selection_top() {
        let items = vec![
            Path::new("a/b/c"), //
            Path::new("a/d"),   //
        ];

        //0 a/
        //1   b/
        //2     c
        //3   d

        let mut tree = FileTree::new(&items, &BTreeSet::new()).unwrap();

        tree.selection = Some(3);

        assert!(tree.move_selection(MoveSelection::Top));
        assert_eq!(tree.selection, Some(0));
    }

    #[test]
    fn test_visible_selection() {
        let items = vec![
            Path::new("a/b/c"),  //
            Path::new("a/b/c2"), //
            Path::new("a/d"),    //
        ];

        //0 a/
        //1   b/
        //2     c
        //3     c2
        //4   d

        let mut tree = FileTree::new(&items, &BTreeSet::new()).unwrap();

        tree.selection = Some(1);
        assert!(tree.move_selection(MoveSelection::Left));
        assert!(tree.move_selection(MoveSelection::Down));
        let s = tree.visual_selection().unwrap();

        assert_eq!(s.count, 3);
        assert_eq!(s.index, 2);
    }

    #[test]
    fn test_selection_page_updown() {
        let items = vec![
            Path::new("a/b/c"),  //
            Path::new("a/b/c2"), //
            Path::new("a/d"),    //
            Path::new("a/e"),    //
        ];

        //0 a/
        //1   b/
        //2     c
        //3     c2
        //4   d
        //5   e

        let mut tree = FileTree::new(&items, &BTreeSet::new()).unwrap();

        tree.window_height.set(Some(3));

        tree.selection = Some(0);
        assert!(tree.move_selection(MoveSelection::PageDown));
        assert_eq!(tree.selection, Some(2));
        assert!(tree.move_selection(MoveSelection::PageDown));
        assert_eq!(tree.selection, Some(4));
        assert!(tree.move_selection(MoveSelection::PageUp));
        assert_eq!(tree.selection, Some(2));
        assert!(tree.move_selection(MoveSelection::PageUp));
        assert_eq!(tree.selection, Some(0));
    }
}
