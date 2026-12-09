use std::{fs, path::Path};

use crossterm::event::KeyCode;

use crate::app::{
    App, View,
    history::tests::render,
    tests::{TestApp, key},
};
use crate::fixture::{git, init_repo, stage_and_commit};

use super::PreviewContent;

fn commit(path: &Path, file: &str, content: &str) {
    fs::write(path.join(file), content).expect("write fixture file");
    stage_and_commit(path, file, content.trim());
}

/// Build `topic`, which changes `a.txt` and adds `b.txt` after forking from `main`.
/// Returns the merge base.
fn topic_repository(path: &Path) -> String {
    init_repo(path);
    commit(path, "a.txt", "base a\n");
    let base = git(path, &["rev-parse", "HEAD"]).trim().to_owned();
    git(path, &["checkout", "-b", "topic"]);
    commit(path, "a.txt", "new a\n");
    commit(path, "b.txt", "new b\n");
    git(path, &["checkout", "main"]);
    commit(path, "base-only.txt", "not part of topic\n");
    git(path, &["checkout", "topic"]);
    base
}

fn preview_loaded(app: &App) -> bool {
    app.history
        .branch_review
        .preview
        .as_ref()
        .is_some_and(|preview| matches!(preview.content, PreviewContent::Loaded(_)))
}

/// Review the checked-out `topic` against `main`.
fn review_against_main(path: &Path) -> TestApp {
    let mut app = TestApp::new(path.into(), View::History);
    app.handle_key(key(KeyCode::Char('b')));
    app.pump_until(|app| {
        app.history
            .branches
            .entries
            .iter()
            .any(|branch| branch.name == "main")
    });
    app.reduce(|reducer| reducer.select_branch_query("main"));
    assert!(app.handle_key(key(KeyCode::Char('='))));
    app.pump_until(preview_loaded);
    app
}

#[test]
fn branch_review_shows_commits_since_the_merge_base() {
    let temp = tempfile::tempdir().expect("temporary repository");
    let path = temp.path();
    let base = topic_repository(path);
    // Neither index nor working-tree changes belong to branch review.
    fs::write(path.join("b.txt"), "not committed\n").expect("edit worktree");

    let mut app = review_against_main(path);
    let review = &app.history.branch_review;
    assert_eq!(review.tree.file_count(), 2);
    assert!(!review.tree.contains_file(b"base-only.txt"));
    assert_eq!(review.bounds.as_ref().unwrap().merge_base, base);
    assert_eq!(review.tree.selected_file().unwrap().0, b"a.txt");

    app.handle_key(key(KeyCode::Char('j')));
    app.pump_until(preview_loaded);
    let view = render(&app, 120, 26);
    assert!(view.contains("new b"), "{view}");
    assert!(!view.contains("not committed"), "{view}");
    assert!(view.contains("topic against main"));
    assert!(view.contains("Merge base"));

    app.handle_key(key(KeyCode::Esc));
    assert!(!app.history.branch_review.open);
    assert!(app.history.branches.open);
}

#[test]
fn branch_review_refresh_unmarks_only_changed_files() {
    let temp = tempfile::tempdir().expect("temporary repository");
    let path = temp.path();
    topic_repository(path);
    let mut app = review_against_main(path);
    app.handle_key(key(KeyCode::Char('v')));
    app.handle_key(key(KeyCode::Char('j')));
    app.handle_key(key(KeyCode::Char('v')));
    assert_eq!(app.history.branch_review.viewed_count(), 2);

    commit(path, "b.txt", "next revision\n");
    let tip = git(path, &["rev-parse", "HEAD"]).trim().to_owned();
    app.handle_key(key(KeyCode::Char('R')));
    app.pump_until(|app| {
        app.history
            .branch_review
            .bounds
            .as_ref()
            .is_some_and(|bounds| bounds.head_tip == tip)
    });
    let review = &app.history.branch_review;
    assert_eq!(review.viewed_count(), 1);
    let (path, file) = review.tree.selected_file().unwrap();
    assert_eq!(path, b"b.txt", "refresh preserves the selected path");
    assert!(!review.is_viewed(file));
    app.handle_key(key(KeyCode::Char('k')));
    let review = &app.history.branch_review;
    assert!(review.is_viewed(review.tree.selected_file().unwrap().1));
}
