use crate::fixture::{git, history_commit, init_repo};
use crate::repository::{
    HistoryCursor, SessionTarget,
    log::{HISTORY_PAGE_SIZE, HistoryTraversal},
};

#[cfg(unix)]
#[test]
fn history_diff_selects_raw_paths_without_matching_their_lossy_spelling() {
    use grit_lib::repo_relpath::storage_string;
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let temp = tempfile::tempdir().expect("repository directory");
    let root = temp.path();
    init_repo(root);
    let raw = OsStr::from_bytes(b"byte-\xff.txt");
    let utf8 = OsStr::new("byte-�.txt");
    std::fs::write(root.join(raw), "raw payload\n").expect("write raw path");
    std::fs::write(root.join(utf8), "UTF-8 payload\n").expect("write UTF-8 path");
    crate::fixture::stage_and_commit(root, ".", "keep filenames distinct");
    let head = git(root, &["rev-parse", "HEAD"]);
    let target = SessionTarget::discover(root).expect("discover fixture");
    let mut traversal = HistoryTraversal::new(&target, 1, 1).expect("walk history");
    let page = traversal.page(1, None).expect("read history");
    let files = &page.entries.first().expect("commit").files;
    let listed = crate::fixture::git_command(root)
        .args(["ls-tree", "-r", "--name-only", "-z", "HEAD"])
        .output()
        .expect("list paths with Git");
    assert!(listed.status.success());
    assert_eq!(
        files
            .iter()
            .map(|file| file.path.as_slice())
            .collect::<Vec<_>>(),
        listed
            .stdout
            .split(|&byte| byte == 0)
            .filter(|path| !path.is_empty())
            .collect::<Vec<_>>()
    );
    for path in [raw, utf8] {
        let git_diff = crate::fixture::git_stdout(
            crate::fixture::git_command(root)
                .args(["show", "--format=", "HEAD", "--"])
                .arg(path),
        );
        let expected = git_diff
            .lines()
            .find(|line| line.starts_with('+') && !line.starts_with("+++"))
            .expect("Git diff body");
        let diff = crate::repository::diff::tree::load(
            &target,
            head.trim(),
            &storage_string(path.as_bytes()),
        )
        .expect("exact commit diff");
        let additions = diff
            .hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .filter(|line| line.line_type == crate::repository::DiffLineType::Add)
            .map(|line| line.content.as_ref())
            .collect::<Vec<_>>();
        assert_eq!(additions, [expected.strip_prefix('+').expect("addition")]);
    }
}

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
    let target = SessionTarget::discover(path).expect("discover fixture");
    let mut traversal = HistoryTraversal::new(&target, 7, 11).expect("traversal");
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
    let target = SessionTarget::discover(repository).expect("discover fixture");
    let mut empty = HistoryTraversal::new(&target, 1, 1).expect("empty traversal");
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
    let mut traversal = HistoryTraversal::new(&target, 2, 2).expect("traversal");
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
    let target = SessionTarget::discover(path).expect("discover fixture");
    let mut traversal = HistoryTraversal::new(&target, 3, 8).expect("traversal");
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
    let mut refreshed = HistoryTraversal::new(&target, 4, 9).expect("refreshed traversal");
    assert!(refreshed.page(4, Some(cursor)).is_err());
    let refreshed_first = refreshed.page(4, None).expect("new first page");
    assert_eq!(
        refreshed_first
            .entries
            .first()
            .expect("refreshed commit")
            .id,
        first.entries.first().expect("original commit").id
    );
}
