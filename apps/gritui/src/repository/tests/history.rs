use super::{git, history_commit, init_repo};
use crate::repository::{
    HistoryCursor,
    history::{HISTORY_PAGE_SIZE, HistoryTraversal},
};

#[test]
fn history_pages_are_bounded_duplicate_free_and_topological_across_refs() {
    let temp = tempfile::tempdir().expect("repository directory");
    let path = temp.path();
    init_repo(path);
    let tree = git(path, &["mktree"]);
    let tree = tree.trim();
    let root = history_commit(path, tree, 1, &[]);
    let right = history_commit(path, tree, 2, &[&root]);
    let mut left = Vec::<String>::new();
    for time in 3..(i64::try_from(HISTORY_PAGE_SIZE).unwrap() * 2 + 3) {
        let parent = left.last().unwrap_or(&root);
        left.push(history_commit(path, tree, time, &[parent]));
    }
    let merge = history_commit(path, tree, 1000, &[left.last().unwrap(), &right]);
    let remote = history_commit(path, tree, 1001, &[&right]);
    let disconnected = history_commit(path, tree, 1002, &[]);
    git(path, &["update-ref", "refs/heads/main", &merge]);
    git(path, &["update-ref", "refs/remotes/origin/topic", &remote]);
    git(
        path,
        &["update-ref", "refs/tags/disconnected", &disconnected],
    );

    // The fixture has distinct dates; assert its full order without using another walker.
    let mut expected = vec![disconnected, remote, merge];
    expected.extend(left.into_iter().rev());
    expected.extend([right, root]);
    let repository = path;
    let mut traversal = HistoryTraversal::new(repository, 7, 11).expect("traversal");
    let mut cursor = None;
    let mut entries = Vec::new();
    loop {
        let page = traversal.page(7, cursor).expect("page");
        assert!(page.entries.len() <= HISTORY_PAGE_SIZE);
        assert!(traversal.pending.len() <= 1);
        cursor = page.next;
        entries.extend(page.entries);
        assert_eq!(traversal.offset, entries.len());
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.id.clone())
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(entries.len(), HISTORY_PAGE_SIZE * 2 + 5);
    assert_eq!(
        entries
            .iter()
            .map(|entry| &entry.id)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        entries.len()
    );
    for (index, entry) in entries.iter().enumerate() {
        for parent in &entry.parents {
            assert!(
                entries
                    .iter()
                    .position(|entry| &entry.id == parent)
                    .expect("parent row")
                    > index
            );
        }
    }
    assert!(
        entries
            .iter()
            .any(|entry| entry.decorations.contains(&"disconnected".to_owned()))
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry.decorations.contains(&"origin/topic".to_owned()))
    );
    assert!(traversal.page(7, cursor).is_err());
}

#[test]
fn history_exhaustion_covers_empty_and_exact_page_boundaries() {
    let temp = tempfile::tempdir().expect("repository directory");
    let repository = temp.path();
    init_repo(repository);
    let mut empty = HistoryTraversal::new(repository, 1, 1).expect("empty traversal");
    let page = empty.page(1, None).expect("empty page");
    assert_eq!(page.entries.len(), 0);
    assert!(page.next.is_none());

    let path = temp.path();
    let tree = git(path, &["mktree"]);
    let mut parent = None;
    for time in 0..i64::try_from(HISTORY_PAGE_SIZE).unwrap() {
        parent = Some(history_commit(
            path,
            tree.trim(),
            time,
            parent.as_deref().as_slice(),
        ));
    }
    git(path, &["update-ref", "refs/heads/main", &parent.unwrap()]);
    let mut traversal = HistoryTraversal::new(repository, 2, 2).expect("traversal");
    let page = traversal.page(2, None).expect("exact page");
    assert_eq!(page.entries.len(), HISTORY_PAGE_SIZE);
    assert!(page.next.is_none());
}

#[test]
fn history_cursors_reject_wrong_generations_sessions_and_replays() {
    let temp = tempfile::tempdir().expect("repository directory");
    let path = temp.path();
    init_repo(path);
    let tree = git(path, &["mktree"]);
    let mut parent = None;
    for time in 0..=i64::try_from(HISTORY_PAGE_SIZE).unwrap() {
        parent = Some(history_commit(
            path,
            tree.trim(),
            time,
            parent.as_deref().as_slice(),
        ));
    }
    git(path, &["update-ref", "refs/heads/main", &parent.unwrap()]);
    let repository = path;
    let mut traversal = HistoryTraversal::new(repository, 3, 8).expect("traversal");
    let first = traversal.page(3, None).expect("first page");
    let cursor = first.next.expect("next cursor");
    assert!(traversal.page(2, Some(cursor)).is_err());
    assert!(
        traversal
            .page(
                3,
                Some(HistoryCursor {
                    session: 7,
                    ..cursor
                })
            )
            .is_err()
    );
    assert!(traversal.page(3, None).is_err());
    assert_eq!(traversal.offset, HISTORY_PAGE_SIZE);
    let last = traversal.page(3, Some(cursor)).expect("last page");
    assert_eq!(last.entries.len(), 1);
    assert!(last.next.is_none());
    assert!(traversal.page(3, Some(cursor)).is_err());
    let mut refreshed = HistoryTraversal::new(repository, 4, 9).expect("refreshed traversal");
    assert!(refreshed.page(4, Some(cursor)).is_err());
    assert_eq!(
        refreshed.page(4, None).expect("new first page").entries[0].id,
        first.entries[0].id
    );
}
