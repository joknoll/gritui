use super::{Expansion, MoveSelection as Move, RowKind, Tree};

fn entries<const N: usize>(paths: [&[u8]; N]) -> impl Iterator<Item = (Vec<u8>, usize)> {
    paths
        .into_iter()
        .zip(1..)
        .map(|(path, payload)| (path.to_vec(), payload))
}

fn labels<T>(tree: &Tree<T>) -> Vec<(&[u8], usize)> {
    tree.rows(0, usize::MAX)
        .map(|row| (row.label, row.depth))
        .collect()
}

#[test]
fn sorts_raw_paths_in_git_order_keeps_payloads_and_folds_only_directory_chains() {
    let mut tree = Tree::default();
    tree.replace(
        entries([
            b"work0",
            b"work/src/bin/run",
            b"work.",
            b"work/src/\xff",
            b"work/src/\xef\xbf\xbd",
            b"solo/file",
        ]),
        Expansion::Expanded,
    );
    let expected: &[(&[u8], usize)] = &[
        (b"solo", 0),
        (b"file", 1),
        (b"work.", 0),
        (b"work/src", 0),
        (b"bin", 1),
        (b"run", 2),
        (b"\xef\xbf\xbd", 1),
        (b"\xff", 1),
        (b"work0", 0),
    ];
    assert_eq!(labels(&tree), expected);
    tree.select_file(b"work/src/\xff");
    assert_eq!(
        tree.selected_file(),
        Some((b"work/src/\xff".as_slice(), &4))
    );
    tree.select_file(b"work/src/\xef\xbf\xbd");
    assert_eq!(
        tree.selected_file(),
        Some((b"work/src/\xef\xbf\xbd".as_slice(), &5))
    );
}

#[test]
fn natural_order_sorts_each_sibling_group_without_changing_raw_paths() {
    let paths: [&[u8]; 10] = [
        b"a.txt",
        b"pack.2/file",
        b"pack/only/file",
        b"v10/z",
        b"v2/file10",
        b"v2/file2",
        b"v2/z3/n",
        b"v2/z20/n",
        b"v2/\xff",
        b"v2/\xef\xbf\xbd",
    ];
    let mut tree = Tree::with_natural_order();
    tree.replace(entries(paths), Expansion::Expanded);
    let expected: &[(&[u8], usize)] = &[
        (b"pack/only", 0),
        (b"file", 1),
        (b"pack.2", 0),
        (b"file", 1),
        (b"v2", 0),
        (b"z3", 1),
        (b"n", 2),
        (b"z20", 1),
        (b"n", 2),
        (b"file2", 1),
        (b"file10", 1),
        (b"\xef\xbf\xbd", 1),
        (b"\xff", 1),
        (b"v10", 0),
        (b"z", 1),
        (b"a.txt", 0),
    ];
    assert_eq!(labels(&tree), expected);

    let mut git_order = Tree::default();
    git_order.replace(entries(paths), Expansion::Collapsed);
    assert_eq!(
        labels(&git_order),
        [
            (b"a.txt".as_slice(), 0),
            (b"pack.2", 0),
            (b"pack/only", 0),
            (b"v10", 0),
            (b"v2", 0)
        ]
    );

    tree.select_file(b"v2/\xff");
    assert_eq!(tree.selected_file(), Some((b"v2/\xff".as_slice(), &9)));
    assert!(tree.move_selection(Move::Left));
    assert_eq!(tree.selected_directory(), Some(b"v2".as_slice()));
    assert!(tree.move_selection(Move::Left));
    assert!(!tree.rows(0, usize::MAX).any(|row| row.label == b"file2"));
    tree.select_file(b"v2/\xef\xbf\xbd");
    assert_eq!(
        tree.selected_file(),
        Some((b"v2/\xef\xbf\xbd".as_slice(), &10))
    );
    assert_eq!(labels(&tree), expected);
}

#[test]
fn motion_and_paging_use_visible_rows() {
    let mut tree = Tree::default();
    tree.replace(
        entries([b"app/bin/a", b"app/doc/b", b"misc/c", b"readme"]),
        Expansion::Collapsed,
    );
    assert_eq!(tree.selection(), (0, 3));
    assert!(!tree.move_selection(Move::Left));
    assert!(tree.move_selection(Move::Right));
    assert_eq!(tree.selection(), (0, 5));
    assert!(tree.move_selection(Move::Right));
    assert_eq!(tree.selected_directory(), Some(b"app/bin".as_slice()));
    assert!(tree.move_selection(Move::Down));
    assert_eq!(tree.selected_directory(), Some(b"app/doc".as_slice()));
    assert!(tree.move_selection(Move::Up));
    assert!(tree.move_selection(Move::Left));
    assert_eq!(tree.selected_directory(), Some(b"app".as_slice()));
    assert!(tree.move_selection(Move::PageDown(3)));
    assert_eq!(tree.selection(), (2, 5));
    assert!(tree.move_selection(Move::End));
    assert_eq!(tree.selection(), (4, 5));
    assert!(tree.move_selection(Move::PageUp(2)));
    assert_eq!(tree.selection(), (3, 5));
    assert!(tree.move_selection(Move::Top));
    assert!(tree.move_selection(Move::Left));
    assert_eq!(tree.selection(), (0, 3));
    assert_eq!(
        tree.rows(1, 1).map(|row| row.label).collect::<Vec<_>>(),
        [b"misc"]
    );
    assert_eq!(tree.rows(3, 3).count(), 0);
    assert_eq!(tree.rows(0, 0).count(), 0);
}

#[test]
fn paging_is_bounded_even_when_the_requested_step_exceeds_the_list() {
    let mut tree = Tree::default();
    tree.replace(entries([b"a", b"b", b"c", b"d"]), Expansion::Expanded);
    tree.select_file(b"c");
    assert!(!tree.move_selection(Move::PageDown(0)));
    assert!(!tree.move_selection(Move::PageUp(1)));
    assert_eq!(tree.selection(), (2, 4));
    assert!(tree.move_selection(Move::PageDown(usize::MAX)));
    assert_eq!(tree.selection(), (3, 4));
    assert!(tree.move_selection(Move::PageUp(usize::MAX)));
    assert_eq!(tree.selection(), (0, 4));
}

#[test]
fn reveal_opens_just_ancestors_and_survives_rebuilds() {
    let mut tree = Tree::default();
    let paths: [&[u8]; 4] = [
        b"app/lib/deep/z",
        b"app/test/y",
        b"logs/x",
        b"app/lib/readme",
    ];
    tree.replace(entries(paths), Expansion::Collapsed);
    tree.select_file(b"app/lib/deep/z");
    tree.select_file(b"missing");
    assert_eq!(
        tree.selected_file(),
        Some((b"app/lib/deep/z".as_slice(), &1))
    );
    tree.replace(
        entries([b"app/bin", paths[1], paths[2], paths[3], paths[0]]),
        Expansion::Collapsed,
    );
    assert_eq!(
        tree.selected_file(),
        Some((b"app/lib/deep/z".as_slice(), &5))
    );
    assert!(
        tree.rows(0, usize::MAX).any(|row| row.label == b"test"
            && matches!(row.kind, RowKind::Directory { collapsed: true }))
    );
    assert!(tree.move_selection(Move::Left));
    assert_eq!(tree.selected_directory(), Some(b"app/lib/deep".as_slice()));
    assert!(tree.move_selection(Move::Left));
    assert!(tree.move_selection(Move::Left));
    assert_eq!(tree.selected_directory(), Some(b"app/lib".as_slice()));
}

#[test]
fn collapse_survives_when_a_parent_folds_into_its_only_child() {
    let mut tree = Tree::default();
    tree.replace(entries([b"root/a", b"root/sub/x"]), Expansion::Expanded);
    assert!(tree.move_selection(Move::Left));
    tree.replace(entries([b"root/sub/x"]), Expansion::Expanded);
    assert_eq!(labels(&tree), [(b"root/sub".as_slice(), 0)]);
    tree.select_file(b"root/sub/x");
    assert_eq!(tree.selection(), (1, 2));
    tree.replace(entries([b"root/a", b"root/sub/x"]), Expansion::Expanded);
    assert_eq!(tree.selection(), (3, 4));
}

#[test]
fn missing_selection_keeps_visual_position_then_clamps_to_end_or_empty() {
    let mut tree = Tree::default();
    tree.replace(
        entries([b"aaa/a", b"bbb", b"ccc", b"ddd"]),
        Expansion::Collapsed,
    );
    tree.select_file(b"ccc");
    assert_eq!(tree.selection(), (2, 4));
    tree.replace(
        entries([b"ddd", b"aaa/a", b"bbb", b"eee"]),
        Expansion::Collapsed,
    );
    assert_eq!(tree.selected_file(), Some((b"ddd".as_slice(), &1)));
    tree.replace(entries([b"aaa/a", b"bbb"]), Expansion::Collapsed);
    assert_eq!(tree.selection(), (1, 2));
    assert_eq!(tree.selected_file(), Some((b"bbb".as_slice(), &2)));
    tree.replace([], Expansion::Collapsed);
    assert_eq!(tree.selection(), (0, 0));
    assert!(!tree.move_selection(Move::End));
    assert!(tree.selected_file().is_none());
}

#[test]
fn restore_directory_selection_without_selecting_a_same_path_status_marker() {
    let mut tree = Tree::default();
    tree.replace(
        entries([b"root/", b"root/sub/leaf", b"root/top"]),
        Expansion::Collapsed,
    );
    assert!(tree.contains_file(b"root/"));
    assert!(tree.move_selection(Move::Down));
    assert_eq!(tree.selected_directory(), Some(b"root".as_slice()));

    tree.replace(
        entries([b"earlier", b"root/", b"root/sub/leaf", b"root/top"]),
        Expansion::Collapsed,
    );
    assert_eq!(tree.selection(), (2, 3));
    assert!(tree.rows(1, 2).any(|row| row.selected
        && row.label == b"root"
        && matches!(row.kind, RowKind::Directory { collapsed: true })));
    assert!(tree.move_selection(Move::Up));
    assert_eq!(tree.selected_file(), Some((b"root/".as_slice(), &2)));
    assert!(
        tree.rows(1, 1)
            .any(|row| row.selected && matches!(row.kind, RowKind::File(&2)))
    );
}

#[test]
fn deep_branching_paths_do_not_wrap_depth() {
    let mut entries = Vec::new();
    let mut path = Vec::new();
    for i in 0..300 {
        path.extend_from_slice(b"d/");
        let mut leaf = path.clone();
        leaf.extend_from_slice(b"side");
        entries.push((leaf, i));
    }
    path.extend_from_slice(b"end");
    entries.push((path.clone(), 300));
    let mut tree = Tree::default();
    tree.replace(entries, Expansion::Collapsed);
    tree.select_file(&path);
    assert_eq!(tree.selected_file(), Some((path.as_slice(), &300)));
    assert_eq!(
        tree.rows(tree.selection().0, 1).next().map(|row| row.depth),
        Some(300)
    );
}

#[test]
fn status_markers_and_repeated_history_paths_are_leaves() {
    let mut tree = Tree::default();
    tree.replace(
        entries([b"changed", b"untracked/", b"changed"]),
        Expansion::Expanded,
    );
    assert_eq!(tree.file_count(), 3);
    assert_eq!(tree.selected_file(), Some((b"changed".as_slice(), &1)));
    assert!(tree.move_selection(Move::Down));
    assert_eq!(tree.selected_file(), Some((b"changed".as_slice(), &3)));
    tree.select_file(b"untracked/");
    assert_eq!(tree.selected_file(), Some((b"untracked/".as_slice(), &2)));
    assert_eq!(
        tree.rows(2, 1).next().map(|row| row.label),
        Some(b"untracked".as_slice())
    );
}
