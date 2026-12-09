use crate::fixture::{
    git, git_bytes, git_command, git_stdout, history_commit, init_repo, linear_history,
    stage_and_commit,
};
use crate::repository::{
    Command, Completion, DiffLineType, RepositoryWorker, SessionTarget,
    log::{HISTORY_PAGE_SIZE, HistoryTraversal},
};
use std::time::Duration;

/// Page size's worth of commit times, as end of range starting at `start`.
fn page_end(start: i64) -> i64 {
    start + i64::try_from(HISTORY_PAGE_SIZE).expect("page size fits a commit time")
}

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
    stage_and_commit(root, ".", "keep filenames distinct");
    let head = git(root, &["rev-parse", "HEAD"]);
    let target = SessionTarget::discover(root).expect("discover fixture");
    let mut traversal = HistoryTraversal::new(&target, 1, 1).expect("walk history");
    let page = traversal.page(1, None).expect("read history");
    let files = &page.entries.first().expect("commit").files;
    let listed = git_bytes(root, &["ls-tree", "-r", "--name-only", "-z", "HEAD"]);
    assert_eq!(
        files
            .iter()
            .map(|file| file.path.as_slice())
            .collect::<Vec<_>>(),
        listed
            .split(|&byte| byte == 0)
            .filter(|path| !path.is_empty())
            .collect::<Vec<_>>()
    );
    for path in [raw, utf8] {
        let git_diff = git_stdout(
            git_command(root)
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
            .filter(|line| line.line_type == DiffLineType::Add)
            .map(|line| line.content.as_ref())
            .collect::<Vec<_>>();
        assert_eq!(additions, [expected.strip_prefix('+').expect("addition")]);
    }
}

#[test]
fn history_pages_follow_topological_order_across_refs() {
    let temp = tempfile::tempdir().expect("repository directory");
    let path = temp.path();
    init_repo(path);
    let tree = git(path, &["mktree"]);
    let tree = tree.trim();
    let root = history_commit(path, tree, 1, &[]);
    let right = history_commit(path, tree, 2, &[&root]);
    let left = linear_history(path, Some(&root), 3..page_end(3));
    let merge = history_commit(path, tree, 1000, &[left.last().expect("left tip"), &right]);
    let remote = history_commit(path, tree, 1001, &[&right]);
    let disconnected = history_commit(path, tree, 1002, &[]);
    git(path, &["update-ref", "refs/heads/main", &merge]);
    git(path, &["update-ref", "refs/remotes/origin/topic", &remote]);
    git(
        path,
        &["update-ref", "refs/tags/disconnected", &disconnected],
    );

    // Fixture has distinct dates; assert its full order without using another walker.
    // `right` comes on second page, after first-page rows that name it as parent.
    let mut expected = vec![disconnected, remote, merge];
    expected.extend(left.into_iter().rev());
    expected.extend([right, root]);
    let target = SessionTarget::discover(path).expect("discover fixture");
    let mut traversal = HistoryTraversal::new(&target, 7, 11).expect("traversal");
    let first = traversal.page(7, None).expect("first page");
    let last = traversal.page(7, first.next).expect("last page");
    assert_eq!(first.entries.len(), HISTORY_PAGE_SIZE);
    assert!(last.next.is_none());
    let entries = [first.entries, last.entries].concat();
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        expected
    );
    let labels = entries
        .iter()
        .take(2)
        .map(|entry| entry.decorations.join(" "))
        .collect::<Vec<_>>();
    assert_eq!(labels, ["disconnected", "origin/topic"]);
}

#[test]
fn history_ends_at_an_exact_page_boundary() {
    let temp = tempfile::tempdir().expect("repository directory");
    let path = temp.path();
    init_repo(path);
    let target = SessionTarget::discover(path).expect("discover fixture");
    let mut empty = HistoryTraversal::new(&target, 1, 1).expect("empty traversal");
    let page = empty.page(1, None).expect("empty page");
    assert_eq!(page.entries.len(), 0);
    assert!(page.next.is_none());

    linear_history(path, None, 0..page_end(0));
    let mut traversal = HistoryTraversal::new(&target, 2, 2).expect("traversal");
    let page = traversal.page(2, None).expect("exact page");
    assert_eq!(page.entries.len(), HISTORY_PAGE_SIZE);
    assert!(page.next.is_none());
}

#[test]
fn history_rejects_stale_cursors() {
    let temp = tempfile::tempdir().expect("repository directory");
    let path = temp.path();
    init_repo(path);
    linear_history(path, None, 0..page_end(1));
    let target = SessionTarget::discover(path).expect("discover fixture");
    let mut traversal = HistoryTraversal::new(&target, 3, 8).expect("traversal");
    let cursor = traversal.page(3, None).expect("first page").next;
    assert!(traversal.page(2, cursor).is_err(), "older generation");
    let last = traversal.page(3, cursor).expect("last page");
    assert_eq!(last.entries.len(), 1);
    assert!(traversal.page(3, cursor).is_err(), "replayed cursor");
}

#[test]
fn status_refresh_keeps_the_history_cursor() {
    let temp = tempfile::tempdir().expect("repository directory");
    let path = temp.path();
    init_repo(path);
    linear_history(path, None, 0..page_end(1));
    let target = SessionTarget::discover(path).expect("discover fixture");
    let worker = RepositoryWorker::start(target);
    let request = |command| {
        worker.commands.send(command).expect("queue command");
        worker
            .completions
            .recv_timeout(Duration::from_secs(10))
            .expect("completion")
    };
    let Completion::History {
        page: Ok(first), ..
    } = request(Command::History {
        generation: 1,
        cursor: None,
    })
    else {
        panic!("expected first History page");
    };
    request(Command::Refresh { generation: 2 });
    let Completion::History { page, .. } = request(Command::History {
        generation: 1,
        cursor: first.next,
    }) else {
        panic!("expected History reply");
    };
    assert_eq!(page.expect("second page").entries.len(), 1);
}
