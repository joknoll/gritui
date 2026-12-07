use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use crossterm::event::KeyCode;

use crate::app::{
    App, View,
    history::tests::{key, render},
    tests::TestApp,
};
use crate::fixture::{git, init_repo, stage_and_commit};

use super::PreviewContent;

fn commit(path: &Path, file: &str, content: &str) {
    fs::write(path.join(file), content).expect("write fixture file");
    stage_and_commit(path, file, content.trim());
}

fn complete_until(app: &mut TestApp, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now()
        .checked_add(Duration::from_secs(10))
        .expect("repository completion deadline");
    while !done(app) {
        let completion = app
            .runtime
            .repository
            .completions
            .recv_deadline(deadline)
            .expect("repository reply");
        app.complete(completion);
    }
}

#[test]
fn branch_review_uses_merge_base_and_retires_only_changed_viewed_files() {
    let temp = tempfile::tempdir().expect("temporary repository");
    let path = temp.path();
    init_repo(path);
    commit(path, "a.txt", "base a\n");
    let base = git(path, &["rev-parse", "HEAD"]).trim().to_owned();
    git(path, &["checkout", "-b", "topic"]);
    commit(path, "a.txt", "new a\n");
    commit(path, "b.txt", "new b\n");
    git(path, &["checkout", "main"]);
    commit(path, "base-only.txt", "not part of topic\n");
    git(path, &["checkout", "topic"]);
    // Neither index nor working-tree changes belong to branch review.
    fs::write(path.join("b.txt"), "not committed\n").expect("edit worktree");

    let mut app = TestApp::new(path.into(), View::History, 30, None, None);
    app.handle_key(key(KeyCode::Char('b')));
    complete_until(&mut app, |app| {
        app.history
            .branches
            .entries
            .iter()
            .any(|e| e.name == "main")
    });
    app.reduce(|reducer| reducer.select_branch_query("topic"));
    assert!(app.handle_key(key(KeyCode::Char('='))));
    assert!(!app.history.branch_review.open);
    assert_eq!(
        app.chrome.message.as_deref(),
        Some("Select another branch to compare with HEAD")
    );

    app.reduce(|reducer| reducer.select_branch_query("main"));
    assert!(!app.handle_key(key(KeyCode::Char('v'))));
    assert!(app.handle_key(key(KeyCode::Char('='))));
    complete_until(&mut app, |app| {
        app.history
            .branch_review
            .preview
            .as_ref()
            .is_some_and(|p| matches!(p.content, PreviewContent::Loaded(_)))
    });
    let review = &app.history.branch_review;
    assert_eq!(review.tree.file_count(), 2);
    assert!(!review.tree.contains_file(b"base-only.txt"));
    assert_eq!(review.bounds.as_ref().unwrap().merge_base, base);
    assert_eq!(review.tree.selected_file().unwrap().0, b"a.txt");

    app.handle_key(key(KeyCode::Char('v')));
    app.handle_key(key(KeyCode::Char('j')));
    complete_until(&mut app, |app| {
        app.history
            .branch_review
            .preview
            .as_ref()
            .is_some_and(|p| matches!(p.content, PreviewContent::Loaded(_)))
    });
    let view = render(&app, 120, 26);
    assert!(view.contains("new b"), "{view}");
    assert!(!view.contains("not committed"), "{view}");
    assert!(view.contains("topic against main"));
    assert!(view.contains("Merge base"));
    app.handle_key(key(KeyCode::Char('v')));
    assert_eq!(app.history.branch_review.viewed_count(), 2);

    commit(path, "b.txt", "next revision\n");
    let tip = git(path, &["rev-parse", "HEAD"]).trim().to_owned();
    app.handle_key(key(KeyCode::Char('R')));
    complete_until(&mut app, |app| {
        app.history
            .branch_review
            .bounds
            .as_ref()
            .is_some_and(|b| b.head_tip == tip)
    });
    let review = &app.history.branch_review;
    assert_eq!(review.viewed_count(), 1);
    let (path, file) = review.tree.selected_file().unwrap();
    assert_eq!(path, b"b.txt", "refresh preserves the selected path");
    assert!(!review.is_viewed(file));
    app.handle_key(key(KeyCode::Char('k')));
    assert!(
        app.history
            .branch_review
            .is_viewed(app.history.branch_review.tree.selected_file().unwrap().1)
    );
    app.handle_key(key(KeyCode::Esc));
    assert!(!app.history.branch_review.open);
    assert!(app.history.branches.open);
    assert_eq!(app.view, View::History);
}
