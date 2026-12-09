use crate::app::{
    App, Effect, Message, RenderMetrics, View,
    tests::{
        completed, input, key, loaded_status_diff, modified, press, send, status_reply,
        unopened_settings,
    },
};
use crate::repository::{
    Command, Completion, DiffKey, DiffLine, DiffLineType, EditAction, FileDiff, FileEdit, Hunk,
    Mutation, StatusDiff, StatusDiffRequest, StatusItemType,
};
use crossterm::event::KeyCode;
use std::time::Instant;

fn unstaged(path: &str) -> DiffKey {
    DiffKey {
        path: path.into(),
        staged: false,
    }
}

fn diff_reply(request: &StatusDiffRequest) -> Message {
    completed(Completion::Diff {
        request: request.clone(),
        result: Ok(Box::new(StatusDiff {
            diff: FileDiff::default(),
            stage_snapshot: None,
            discard_snapshot: None,
        })),
    })
}

fn requested_diff(effects: &[Effect]) -> &StatusDiffRequest {
    effects
        .iter()
        .find_map(|effect| {
            let Effect::Repository(Command::Diff(request)) = effect else {
                return None;
            };
            Some(request)
        })
        .expect("Status diff request")
}

#[test]
fn tree_moves_with_h_and_l_keep_the_preview_on_the_file_enter_stages() {
    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    send(&mut app, Message::Start);
    let unstaged_items = ["dir/a.txt", "dir/b.txt"].map(modified).into();
    send(
        &mut app,
        completed(status_reply(1, unstaged_items, Vec::new())),
    );
    let effects = press(&mut app, KeyCode::Char('G'));
    let b = requested_diff(&effects);
    assert_eq!(b.key, unstaged("dir/b.txt"));
    send(&mut app, diff_reply(b));
    assert!(app.diff.file().is_some());

    // To the directory: no file is selected, so no file's diff is shown.
    assert!(press(&mut app, KeyCode::Char('h')).is_empty());
    assert!(app.diff.status_key().is_none());
    assert!(app.diff.file().is_none());
    // Collapsing and expanding the directory keeps the selection, so nothing is requested.
    assert!(press(&mut app, KeyCode::Char('h')).is_empty());
    assert!(press(&mut app, KeyCode::Char('l')).is_empty());

    let effects = press(&mut app, KeyCode::Char('l'));
    let a = requested_diff(&effects);
    assert_eq!(a.key, unstaged("dir/a.txt"));
    assert_eq!(app.diff.status_key(), Some(&unstaged("dir/a.txt")));
    send(&mut app, diff_reply(b));
    assert!(
        app.diff.file().is_none(),
        "the previous file's diff is obsolete"
    );
    send(&mut app, diff_reply(a));
    assert!(app.diff.file().is_some());

    let effects = press(&mut app, KeyCode::Enter);
    assert!(matches!(
        effects.as_slice(),
        [Effect::Repository(Command::Mutate {
            mutation: Mutation::Edit(FileEdit {
                path,
                action: EditAction::Stage,
            }),
            ..
        })] if path == "dir/a.txt"
    ));
}

#[test]
fn discard_warns_only_for_an_applicable_row_without_approval() {
    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    app.status.unstaged_tree.replace(
        [(b"a.txt".to_vec(), StatusItemType::Modified)],
        crate::paths::Expansion::Expanded,
    );
    app.status.focus = super::Focus::Diff;
    app.diff.open(loaded_status_diff(
        "a.txt",
        FileDiff {
            lines: 2,
            hunks: vec![Hunk {
                header_hash: 1,
                lines: vec![
                    DiffLine {
                        line_type: DiffLineType::Header,
                        ..DiffLine::default()
                    },
                    DiffLine::default(),
                ],
            }],
            ..FileDiff::default()
        },
    ));

    assert!(press(&mut app, KeyCode::Char('r')).is_empty());
    assert_eq!(
        app.chrome.message(),
        Some("Cannot safely discard part of this diff")
    );
    assert!(!app.modal_open());

    app.diff.selected = 1;
    assert!(press(&mut app, KeyCode::Char('r')).is_empty());
    assert!(app.chrome.message().is_none());
    assert!(!app.modal_open());
}

#[test]
fn reselected_status_diff_and_highlight_require_the_latest_request() {
    use crate::app::{Highlighted, SyntaxTarget};

    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    send(&mut app, Message::Start);
    let initial = send(
        &mut app,
        completed(status_reply(
            1,
            ["a.txt", "b.txt"].map(modified).into(),
            Vec::new(),
        )),
    );
    let first = requested_diff(&initial);
    send(&mut app, diff_reply(first));

    press(&mut app, KeyCode::Char('j'));
    let latest = press(&mut app, KeyCode::Char('k'));
    let latest = requested_diff(&latest);
    assert_eq!(first.key, latest.key);
    assert_ne!(first.revision, latest.revision);
    assert!(send(&mut app, diff_reply(first)).is_empty());
    assert!(app.diff.file().is_none());

    press(&mut app, KeyCode::Char('g'));
    app.update(
        input(key(KeyCode::Char('g'))),
        Instant::now(),
        0,
        RenderMetrics::default(),
    );
    // A refused repeat leaves the accepted request eligible to complete.
    assert!(!send(&mut app, diff_reply(latest)).is_empty());
    assert!(app.diff.file().is_some());
    let highlight = |request| {
        Message::Highlighted(Highlighted {
            target: SyntaxTarget::Status(request),
            syntax: vec![Vec::new()],
        })
    };
    let now = Instant::now();
    let metrics = RenderMetrics::default();
    assert!(
        !app.update(highlight(first.clone()), now, 0, metrics)
            .changed
    );
    assert!(
        app.update(highlight(latest.clone()), now, 0, metrics)
            .changed
    );
}
