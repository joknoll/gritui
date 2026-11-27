use super::{
    FileTreeItem,
    error::{Error, Result},
};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct FileTreeItems {
    pub(crate) tree_items: Vec<FileTreeItem>,
}

impl FileTreeItems {
    pub(crate) fn new(list: &[&Path], collapsed: &BTreeSet<&String>) -> Result<Self> {
        let (mut items, paths) = Self::create_items(list, collapsed)?;

        Self::fold_paths(&mut items, &paths);

        let mut tree = Self { tree_items: items };
        tree.update_visibility(None, 0);
        Ok(tree)
    }

    fn create_items<'a>(
        list: &'a [&Path],
        collapsed: &BTreeSet<&String>,
    ) -> Result<(Vec<FileTreeItem>, HashMap<&'a Path, usize>)> {
        let mut items = Vec::with_capacity(list.len());
        let mut paths_added: HashMap<&Path, usize> = HashMap::with_capacity(list.len());

        for e in list {
            Self::push_dirs(e, &mut items, &mut paths_added, collapsed)?;
            items.push(FileTreeItem::new_file(e)?);
        }

        Ok((items, paths_added))
    }

    /// how many individual items (files/paths) are in the list
    pub(crate) const fn len(&self) -> usize {
        self.tree_items.len()
    }

    pub(crate) fn iterate(
        &self,
        start: usize,
        max_amount: usize,
    ) -> impl Iterator<Item = (usize, &FileTreeItem)> {
        let limit = if max_amount == 0 {
            0
        } else {
            max_amount.saturating_add(1)
        };
        self.tree_items
            .iter()
            .enumerate()
            .skip(start)
            .filter(|(_, item)| item.info().is_visible())
            .take(limit)
    }

    fn push_dirs<'a>(
        item_path: &'a Path,
        nodes: &mut Vec<FileTreeItem>,
        // helps to only add new nodes for paths that were not added before
        // we also count the number of children a node has for later folding
        paths_added: &mut HashMap<&'a Path, usize>,
        collapsed: &BTreeSet<&String>,
    ) -> Result<()> {
        let mut ancestors = item_path.ancestors().skip(1).collect::<Vec<_>>();
        ancestors.reverse();

        for c in &ancestors {
            if c.parent().is_some() && !paths_added.contains_key(c) {
                // add node and set count to have no children
                paths_added.insert(c, 0);

                // increase the number of children in the parent node count
                if let Some(parent) = c.parent()
                    && !parent.as_os_str().is_empty()
                {
                    *paths_added.entry(parent).or_insert(0) += 1;
                }

                //TODO: make non alloc
                let path_string = Self::path_to_string(c)?;
                let is_collapsed = collapsed.contains(&path_string);
                nodes.push(FileTreeItem::new_path(c, is_collapsed)?);
            }
        }

        // increase child count in parent node (the above ancenstor ignores the leaf component)
        if let Some(parent) = item_path.parent() {
            *paths_added.entry(parent).or_insert(0) += 1;
        }

        Ok(())
    }

    //TODO: return ref
    fn path_to_string(p: &Path) -> Result<String> {
        Ok(p.to_str()
            .map_or_else(|| Err(Error::InvalidPath(p.to_path_buf())), Ok)?
            .to_string())
    }

    pub(crate) fn collapse(&mut self, index: usize) {
        if self.tree_items[index].kind().is_path() {
            self.tree_items[index].collapse_path();

            let path = PathBuf::from(self.tree_items[index].info().full_path_str());

            for i in index + 1..self.tree_items.len() {
                let item = &mut self.tree_items[i];

                let item_path = Path::new(item.info().full_path_str());

                if item_path.starts_with(&path) {
                    item.hide();
                } else {
                    break;
                }
            }
        }
    }

    pub(crate) fn expand(&mut self, index: usize) {
        if self.tree_items[index].kind().is_path() {
            self.tree_items[index].expand_path();

            let full_path = PathBuf::from(self.tree_items[index].info().full_path_str());

            self.update_visibility(Some(&full_path), index + 1);
        }
    }

    /// makes sure `index` is visible.
    /// this expands all parents and shows all siblings
    pub(crate) fn show_element(&mut self, index: usize) {
        let item = &self.tree_items[index];
        if item.info().full_path().parent().is_none() {
            return;
        }
        let selected_indent = item.info().indent();
        let mut indent = selected_indent;

        for item in self.tree_items[..=index].iter_mut().rev() {
            if item.info().indent() == indent {
                item.show();
            } else if Some(item.info().indent()) == indent.checked_sub(1) {
                // this must be our parent

                item.expand_path();

                if item.info().is_visible() {
                    // early out if parent already visible
                    break;
                }

                item.show();
                if item.info().full_path().parent().is_none() {
                    return;
                }
                indent = item.info().indent();
            }
        }

        indent = selected_indent;
        for item in &mut self.tree_items[index + 1..] {
            if item.info().indent() == indent {
                item.show();
            } else if Some(item.info().indent()) == indent.checked_sub(1) {
                item.show();
                if item.info().full_path().parent().is_none() {
                    return;
                }
                indent = item.info().indent();
            }
        }
    }

    fn update_visibility(&mut self, prefix: Option<&Path>, start_idx: usize) {
        // if we are in any subpath that is collapsed we keep skipping over it
        let mut inner_collapsed: Option<PathBuf> = None;

        for item in &mut self.tree_items[start_idx..] {
            let item_path = Path::new(item.info().full_path_str());
            if let Some(ref collapsed_path) = inner_collapsed {
                if item_path.starts_with(collapsed_path) {
                    if prefix.is_none() {
                        item.hide();
                    }
                    // we are still in a collapsed inner path
                    continue;
                }
                inner_collapsed = None;
            }

            if item.kind().is_path_collapsed() {
                // we encountered an inner path that is still collapsed
                inner_collapsed = Some(item_path.into());
            }

            if prefix.is_some_and(|prefix| !item_path.starts_with(prefix)) {
                return;
            }
            item.show();
        }
    }

    fn fold_paths(items: &mut Vec<FileTreeItem>, paths: &HashMap<&Path, usize>) {
        let mut i = 0;

        while i < items.len() {
            let item = &items[i];
            if item.kind().is_path() {
                let children = paths.get(&Path::new(item.info().full_path_str()));

                if let Some(children) = children
                    && *children == 1
                {
                    if i + 1 >= items.len() {
                        return;
                    }

                    if items.get(i + 1).is_some_and(|item| item.kind().is_path()) {
                        let next_item = items.remove(i + 1);
                        let item_mut = &mut items[i];
                        item_mut.fold(next_item);

                        let prefix = item_mut.info().full_path_str().to_owned();

                        Self::unindent(items, &prefix, i + 1);
                        continue;
                    }
                }
            }

            i += 1;
        }
    }

    fn unindent(items: &mut [FileTreeItem], prefix: &str, start: usize) {
        for elem in items.iter_mut().skip(start) {
            if elem.info().full_path_str().starts_with(prefix) {
                elem.unindent();
            } else {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simple() {
        let items = vec![
            Path::new("file.txt"), //
        ];

        let res = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        assert!(res.tree_items[0].info().is_visible());
        assert_eq!(res.tree_items[0].info().indent(), 0);
        assert_eq!(res.tree_items[0].info().path(), items[0]);
        assert_eq!(res.tree_items[0].info().full_path(), items[0]);

        let items = vec![
            Path::new("file.txt"),  //
            Path::new("file2.txt"), //
        ];

        let res = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        assert_eq!(res.tree_items.len(), 2);
        assert_eq!(res.tree_items.len(), res.len());
        assert_eq!(res.tree_items[1].info().path(), items[1]);
    }

    #[test]
    fn test_push_path() {
        let mut items = Vec::new();
        let mut paths: HashMap<&Path, usize> = HashMap::new();

        FileTreeItems::push_dirs(Path::new("a/b/c"), &mut items, &mut paths, &BTreeSet::new())
            .unwrap();

        assert_eq!(*paths.get(&Path::new("a")).unwrap(), 1);

        FileTreeItems::push_dirs(
            Path::new("a/b2/c"),
            &mut items,
            &mut paths,
            &BTreeSet::new(),
        )
        .unwrap();

        assert_eq!(*paths.get(&Path::new("a")).unwrap(), 2);
    }

    #[test]
    fn test_push_path2() {
        let mut items = Vec::new();
        let mut paths: HashMap<&Path, usize> = HashMap::new();

        FileTreeItems::push_dirs(Path::new("a/b/c"), &mut items, &mut paths, &BTreeSet::new())
            .unwrap();

        assert_eq!(*paths.get(&Path::new("a")).unwrap(), 1);
        assert_eq!(*paths.get(&Path::new("a/b")).unwrap(), 1);

        FileTreeItems::push_dirs(Path::new("a/b/d"), &mut items, &mut paths, &BTreeSet::new())
            .unwrap();

        assert_eq!(*paths.get(&Path::new("a")).unwrap(), 1);
        assert_eq!(*paths.get(&Path::new("a/b")).unwrap(), 2);
    }

    #[test]
    fn test_folder() {
        let items = vec![
            Path::new("a/file.txt"), //
        ];

        let res = FileTreeItems::new(&items, &BTreeSet::new())
            .unwrap()
            .tree_items
            .iter()
            .map(|i| i.info().full_path_str().to_string())
            .collect::<Vec<_>>();

        assert_eq!(res, vec![String::from("a"), String::from("a/file.txt"),]);
    }

    #[test]
    fn test_indent() {
        let items = vec![
            Path::new("a/b/file.txt"), //
        ];

        let list = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();
        let mut res = list
            .tree_items
            .iter()
            .map(|i| (i.info().indent(), i.info().path()));

        assert_eq!(res.next(), Some((0, Path::new("a/b"))));
        assert_eq!(res.next(), Some((1, Path::new("file.txt"))));
    }

    #[test]
    fn test_indent_folder_file_name() {
        let items = vec![
            Path::new("a/b"),   //
            Path::new("a.txt"), //
        ];

        let list = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();
        let mut res = list
            .tree_items
            .iter()
            .map(|i| (i.info().indent(), i.info().path_str()));

        assert_eq!(res.next(), Some((0, "a")));
        assert_eq!(res.next(), Some((1, "b")));
        assert_eq!(res.next(), Some((0, "a.txt")));
    }

    #[test]
    fn test_folder_dup() {
        let items = vec![
            Path::new("a/file.txt"),  //
            Path::new("a/file2.txt"), //
        ];

        let tree = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        assert_eq!(tree.len(), 3);

        let res = tree
            .tree_items
            .iter()
            .map(|i| i.info().full_path_str().to_string())
            .collect::<Vec<_>>();

        assert_eq!(
            res,
            vec![
                String::from("a"),
                String::from("a/file.txt"),
                String::from("a/file2.txt"),
            ]
        );
    }

    #[test]
    fn test_collapse() {
        let items = vec![
            Path::new("a/file1.txt"), //
            Path::new("b/file2.txt"), //
        ];

        let mut tree = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        assert!(tree.tree_items[1].info().is_visible());

        tree.collapse(0);

        assert!(!tree.tree_items[1].info().is_visible());
    }

    #[test]
    fn test_iterate_collapsed() {
        let items = vec![
            Path::new("a/file1.txt"), //
            Path::new("b/file2.txt"), //
        ];

        let mut tree = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        tree.collapse(0);

        let mut it = tree.iterate(0, 10);

        assert_eq!(it.next().unwrap().0, 0);
        assert_eq!(it.next().unwrap().0, 2);
        assert_eq!(it.next().unwrap().0, 3);
        assert!(it.next().is_none());
    }

    fn get_visible(tree: &FileTreeItems) -> Vec<bool> {
        tree.tree_items
            .iter()
            .map(|e| e.info().is_visible())
            .collect::<Vec<_>>()
    }

    #[test]
    fn test_expand() {
        let items = vec![
            Path::new("a/b/c"), //
            Path::new("a/d"),   //
        ];

        //0 a/
        //1   b/
        //2     c
        //3   d

        let mut tree = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        tree.collapse(1);
        assert_eq!(get_visible(&tree), vec![true, true, false, true]);

        tree.expand(1);

        let visibles = get_visible(&tree);

        assert_eq!(
            visibles,
            vec![
                true, //
                true, //
                true, //
                true,
            ]
        );
    }

    #[test]
    fn test_expand_bug() {
        let items = vec![
            Path::new("a/b/c"),  //
            Path::new("a/b2/d"), //
        ];

        //0 a/
        //1   b/
        //2     c
        //3   b2/
        //4     d

        let mut tree = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        tree.collapse(1);
        tree.collapse(0);

        assert_eq!(
            get_visible(&tree),
            vec![
                true,  //
                false, //
                false, //
                false, //
                false,
            ]
        );

        tree.expand(0);

        assert_eq!(
            get_visible(&tree),
            vec![
                true,  //
                true,  //
                false, //
                true,  //
                true,
            ]
        );
    }

    #[test]
    fn test_collapse_too_much() {
        let items = vec![
            Path::new("a/b"),  //
            Path::new("a2/c"), //
        ];

        //0 a/
        //1   b
        //2 a2/
        //3   c

        let mut tree = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        tree.collapse(0);
        assert_eq!(get_visible(&tree), vec![true, false, true, true]);
    }

    #[test]
    fn test_expand_with_collapsed_sub_parts() {
        let items = vec![
            Path::new("a/b/c"), //
            Path::new("a/d"),   //
        ];

        //0 a/
        //1   b/
        //2     c
        //3   d

        let mut tree = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        tree.collapse(1);
        assert_eq!(get_visible(&tree), vec![true, true, false, true]);

        tree.collapse(0);

        let visibles = get_visible(&tree);

        assert_eq!(
            visibles,
            vec![
                true,  //
                false, //
                false, //
                false,
            ]
        );

        tree.expand(0);

        let visible = get_visible(&tree);

        assert_eq!(
            visible,
            vec![
                true,  //
                true,  //
                false, //
                true,
            ]
        );
    }

    #[test]
    fn test_show_element() {
        let items = vec![
            Path::new("a/b/c"),  //
            Path::new("a/b2/d"), //
            Path::new("a/b2/e"), //
        ];

        //0 a/
        //1   b/
        //2     c
        //3   b2/
        //4   	d
        //5     e

        let mut tree = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        tree.collapse(1);
        tree.collapse(3);
        tree.collapse(0);

        tree.show_element(5);
        assert!(tree.tree_items[3].kind().is_path());
        assert!(!tree.tree_items[3].kind().is_path_collapsed());

        assert_eq!(
            get_visible(&tree),
            vec![
                true,  //
                true,  //
                false, //
                true,  //
                true,  //
                true,
            ]
        );
    }

    #[test]
    fn test_show_element_later_elements() {
        let items = vec![
            Path::new("a/b"), //
            Path::new("a/c"), //
        ];

        //0 a/
        //1   b
        //2   c

        let mut tree = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        tree.collapse(0);
        assert_eq!(get_visible(&tree), vec![true, false, false]);

        tree.show_element(1);

        assert_eq!(
            get_visible(&tree),
            vec![
                true, //
                true, //
                true, //
            ]
        );
    }

    #[test]
    fn test_show_element_downward_parent() {
        let items = vec![
            Path::new("a/b/c"), //
            Path::new("a/d"),   //
            Path::new("a/e"),   //
        ];

        //0 a/
        //1   b/
        //2     c
        //3   d
        //4   e

        let mut tree = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        tree.collapse(1);
        tree.collapse(0);

        tree.show_element(2);

        assert_eq!(
            get_visible(&tree),
            vec![
                true, //
                true, //
                true, //
                true, //
                true, //
            ]
        );
    }

    #[test]
    fn test_show_element_expand_visible_parent() {
        let items = vec![
            Path::new("a/b"), //
        ];

        //0 a/
        //1   b

        let mut tree = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        tree.collapse(0);
        assert_eq!(get_visible(&tree), vec![true, false]);

        tree.show_element(1);
        assert!(tree.tree_items[0].kind().is_path());
        assert!(!tree.tree_items[0].kind().is_path_collapsed());

        assert_eq!(
            get_visible(&tree),
            vec![
                true, //
                true, //
            ]
        );
    }
}

#[cfg(test)]
mod test_merging {
    use super::*;

    #[test]
    fn test_merge_simple() {
        let list = vec![Path::new("a/b/c")];
        let (mut items, paths) = FileTreeItems::create_items(&list, &BTreeSet::new()).unwrap();

        assert_eq!(items.len(), 3);

        FileTreeItems::fold_paths(&mut items, &paths);

        assert_eq!(items.len(), 2);
    }

    #[test]
    fn test_merge_simple2() {
        let list = vec![
            Path::new("a/b/c"), //
            Path::new("a/b/d"), //
        ];
        let (mut items, paths) = FileTreeItems::create_items(&list, &BTreeSet::new()).unwrap();

        assert_eq!(paths.len(), 2);
        assert_eq!(*paths.get(&Path::new("a")).unwrap(), 1);
        assert_eq!(*paths.get(&Path::new("a/b")).unwrap(), 2);
        assert_eq!(items.len(), 4);

        FileTreeItems::fold_paths(&mut items, &paths);

        assert_eq!(items.len(), 3);
    }

    #[test]
    fn test_merge_indent() {
        let list = vec![
            Path::new("a/b/c/d"), //
            Path::new("a/e/f"),   //
        ];

        //0:0 a/
        //1:1   b/c
        //2:2     d
        //3:1   e/
        //4:2     f

        let (mut items, paths) = FileTreeItems::create_items(&list, &BTreeSet::new()).unwrap();

        assert_eq!(items.len(), 6);

        assert_eq!(paths.len(), 4);
        assert_eq!(*paths.get(&Path::new("a")).unwrap(), 2);
        assert_eq!(*paths.get(&Path::new("a/b")).unwrap(), 1);
        assert_eq!(*paths.get(&Path::new("a/b/c")).unwrap(), 1);
        assert_eq!(*paths.get(&Path::new("a/e")).unwrap(), 1);

        FileTreeItems::fold_paths(&mut items, &paths);

        let indents: Vec<u8> = items.iter().map(|i| i.info().indent()).collect();
        assert_eq!(indents, vec![0, 1, 2, 1, 2]);
    }

    #[test]
    fn test_merge_single_paths() {
        let items = vec![
            Path::new("a/b/c"), //
            Path::new("a/b/d"), //
        ];

        //0 a/b/
        //1   c
        //2   d

        let tree = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        let mut it = tree
            .iterate(0, 10)
            .map(|(_, item)| item.info().full_path_str());

        assert_eq!(it.next().unwrap(), "a/b");
        assert_eq!(it.next().unwrap(), "a/b/c");
        assert_eq!(it.next().unwrap(), "a/b/d");
        assert_eq!(it.next(), None);
    }

    #[test]
    fn test_merge_nothing() {
        let items = vec![
            Path::new("a/b/c"),  //
            Path::new("a/b2/d"), //
        ];

        //0 a/
        //1   b/
        //2     c
        //3   b2/
        //4     d

        let tree = FileTreeItems::new(&items, &BTreeSet::new()).unwrap();

        let mut it = tree
            .iterate(0, 10)
            .map(|(_, item)| item.info().full_path_str());

        assert_eq!(it.next().unwrap(), "a");
        assert_eq!(it.next().unwrap(), "a/b");
        assert_eq!(it.next().unwrap(), "a/b/c");
        assert_eq!(it.next().unwrap(), "a/b2");
        assert_eq!(it.next().unwrap(), "a/b2/d");
        assert_eq!(it.next(), None);
    }
}
