use crate::app::{
    App, Effect, Message, RefreshScope, RenderMetrics, RepositoryMessage, View,
    tests::{
        added_line, completed, header_line, input, key, loaded_status_diff, modified, one_hunk,
        press, send, status_reply, unopened_settings,
    },
};
use crate::repository::{
    Command, Completion, DiffKey, DiffLine, EditAction, FileDiff, FileEdit, Mutation, StatusDiff,
    StatusDiffRequest, StatusItemType,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::Instant;

fn unstaged(path: &str) -> DiffKey {
    DiffKey {
        path: path.into(),
        staged: false,
    }
}

fn diff_reply(request: &StatusDiffRequest) -> Message {
    file_reply(request, FileDiff::default())
}

fn file_reply(request: &StatusDiffRequest, diff: FileDiff) -> Message {
    completed(Completion::Diff {
        request: request.clone(),
        result: Ok(Box::new(StatusDiff {
            diff,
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

fn status_with(paths: [&str; 2]) -> (App, Vec<Effect>) {
    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    send(&mut app, Message::Start);
    let rows = paths.map(modified).into();
    let effects = send(&mut app, completed(status_reply(1, rows, Vec::new())));
    (app, effects)
}

#[test]
fn h_and_l_move_between_a_directory_and_its_files() {
    let (mut app, _) = status_with(["dir/a.txt", "dir/b.txt"]);
    let effects = press(&mut app, KeyCode::Char('G'));
    send(&mut app, diff_reply(requested_diff(&effects)));
    assert!(app.diff.file().is_some());

    // Directory has no diff to show.
    assert!(press(&mut app, KeyCode::Char('h')).is_empty());
    assert!(app.diff.status_key().is_none());
    assert!(app.diff.file().is_none());
    // Collapsing and expanding keep directory selected.
    assert!(press(&mut app, KeyCode::Char('h')).is_empty());
    assert!(press(&mut app, KeyCode::Char('l')).is_empty());

    let effects = press(&mut app, KeyCode::Char('l'));
    assert_eq!(requested_diff(&effects).key, unstaged("dir/a.txt"));
}

#[test]
fn enter_stages_the_selected_file() {
    let (mut app, _) = status_with(["a.txt", "b.txt"]);
    let effects = press(&mut app, KeyCode::Enter);
    assert!(matches!(
        effects.as_slice(),
        [Effect::Repository(Command::Mutate {
            mutation: Mutation::Edit(FileEdit {
                path,
                action: EditAction::Stage,
            }),
            ..
        })] if path == "a.txt"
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
    let diff = one_hunk(vec![header_line("@@ -1 +1 @@"), DiffLine::default()]);
    app.diff.open(loaded_status_diff("a.txt", diff));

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

/// Refreshes Status after worktree change and answers its diff request with `diff`.
fn refresh_with(app: &mut App, generation: u64, diff: FileDiff) {
    let changed = RepositoryMessage::Changed(RefreshScope::Status);
    send(app, Message::Repository(changed));
    let rows = vec![modified("a.txt"), modified("b.txt")];
    let effects = send(app, completed(status_reply(generation, rows, Vec::new())));
    send(app, file_reply(requested_diff(&effects), diff));
}

/// Diff of new file with `count` lines.
fn lines(count: u32) -> FileDiff {
    let mut lines = vec![header_line("@@ -0,0 +1 @@")];
    lines.extend((1..=count).map(|number| added_line(number, "line")));
    one_hunk(lines)
}

#[test]
fn refresh_keeps_the_diff_position_of_the_same_file() {
    let (mut app, initial) = status_with(["a.txt", "b.txt"]);
    send(&mut app, file_reply(requested_diff(&initial), lines(4)));
    app.diff.horizontal = 2;
    press(&mut app, KeyCode::Char('l'));
    press(&mut app, KeyCode::Char('j'));
    press(&mut app, KeyCode::Char('j'));
    press(&mut app, KeyCode::Char('v'));
    press(&mut app, KeyCode::Char('j'));
    assert_eq!((app.diff.selected, app.diff.visual_anchor), (3, Some(2)));

    refresh_with(&mut app, 2, lines(4));
    assert_eq!((app.diff.selected, app.diff.visual_anchor), (3, Some(2)));
    assert_eq!(app.diff.horizontal, 2);

    // Shorter diff clamps cursor and drops range that no longer fits.
    refresh_with(&mut app, 3, lines(1));
    assert_eq!((app.diff.selected, app.diff.visual_anchor), (1, None));
    assert_eq!(app.diff.horizontal, 2);

    // Another file starts at top.
    press(&mut app, KeyCode::Esc);
    let effects = press(&mut app, KeyCode::Char('j'));
    send(&mut app, file_reply(requested_diff(&effects), lines(4)));
    assert_eq!((app.diff.selected, app.diff.horizontal), (0, 0));
}

#[test]
fn control_keys_scroll_the_diff_but_never_run_list_commands() {
    let control = |character| {
        input(KeyEvent::new(
            KeyCode::Char(character),
            KeyModifiers::CONTROL,
        ))
    };
    let (mut app, initial) = status_with(["a.txt", "b.txt"]);
    send(&mut app, file_reply(requested_diff(&initial), lines(30)));

    for character in ['a', 'f', 'p', 'r', 'c', 'w'] {
        assert!(send(&mut app, control(character)).is_empty());
        assert!(!app.modal_open());
        assert_eq!(app.status.focus, super::Focus::Unstaged);
    }
    assert!(!app.operations.running());

    press(&mut app, KeyCode::Char('l'));
    send(&mut app, control('f'));
    assert_eq!(app.diff.selected, 20);
    send(&mut app, control('b'));
    assert_eq!(app.diff.selected, 0);
    send(&mut app, control('d'));
    assert_eq!(app.diff.selected, 10);
    send(&mut app, control('u'));
    assert_eq!(app.diff.selected, 0);
}

#[test]
fn leaving_the_diff_leaves_fullscreen() {
    use super::Focus;

    let (mut app, initial) = status_with(["a.txt", "b.txt"]);
    send(
        &mut app,
        file_reply(requested_diff(&initial), FileDiff::default()),
    );
    let leave = [
        (key(KeyCode::Char('w')), Focus::Unstaged),
        (key(KeyCode::Tab), Focus::Unstaged),
        (key(KeyCode::Esc), Focus::Unstaged),
        (
            KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
            Focus::Staged,
        ),
    ];
    for (leave, focus) in leave {
        press(&mut app, KeyCode::Char('l'));
        press(&mut app, KeyCode::Char('l'));
        assert!(app.diff.fullscreen);
        send(&mut app, input(leave));
        assert_eq!(app.status.focus, focus);
        assert!(!app.diff.fullscreen);
    }
}

#[test]
fn tab_skips_the_diff_when_the_list_has_no_file() {
    use super::Focus;

    let back_tab = || input(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
    let (mut app, _) = status_with(["a.txt", "b.txt"]);
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.status.focus, Focus::Staged);
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.status.focus, Focus::Unstaged);
    send(&mut app, back_tab());
    assert_eq!(app.status.focus, Focus::Diff);
    send(&mut app, back_tab());
    assert_eq!(app.status.focus, Focus::Staged);

    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    send(&mut app, Message::Start);
    let staged = vec![modified("a.txt")];
    send(&mut app, completed(status_reply(1, Vec::new(), staged)));
    assert_eq!(app.status.focus, Focus::Unstaged);
    send(&mut app, back_tab());
    assert_eq!(app.status.focus, Focus::Staged);
    send(&mut app, back_tab());
    assert_eq!(app.status.focus, Focus::Unstaged);
}

#[test]
fn discard_hint_shows_only_in_unstaged_list() {
    use crate::app::{RenderState, style::Palette, tests::buffer_text};
    use ratatui::{Terminal, backend::TestBackend};

    let help = |app: &App| {
        let mut terminal = Terminal::new(TestBackend::new(80, 120)).unwrap();
        terminal
            .draw(|frame| {
                app.draw_help(frame, &mut RenderState::default(), 0, &Palette::for_test());
            })
            .unwrap();
        buffer_text(terminal.backend().buffer())
    };
    let (mut app, _) = status_with(["a.txt", "b.txt"]);
    assert!(help(&app).contains("discard"));
    press(&mut app, KeyCode::Char('w'));
    assert_eq!(app.status.focus, super::Focus::Staged);
    assert!(!help(&app).contains("discard"));
}

#[test]
fn refresh_moving_to_another_file_forgets_half_typed_delete() {
    let (mut app, initial) = status_with(["a.txt", "b.txt"]);
    send(&mut app, diff_reply(requested_diff(&initial)));
    press(&mut app, KeyCode::Char('d'));
    assert!(app.notes.pending_delete);
    // Refresh drops selected file, so selection moves to next one.
    send(
        &mut app,
        Message::Repository(RepositoryMessage::Changed(RefreshScope::Status)),
    );
    let effects = send(
        &mut app,
        completed(status_reply(2, vec![modified("b.txt")], Vec::new())),
    );
    assert_eq!(requested_diff(&effects).key, unstaged("b.txt"));
    assert!(!app.notes.pending_delete);
}

#[test]
fn reselecting_a_file_ignores_its_older_diff_and_highlight() {
    use crate::app::{Highlighted, SyntaxTarget};

    let (mut app, initial) = status_with(["a.txt", "b.txt"]);
    let first = requested_diff(&initial);
    send(&mut app, diff_reply(first));

    press(&mut app, KeyCode::Char('j'));
    let latest = press(&mut app, KeyCode::Char('k'));
    let latest = requested_diff(&latest);
    assert_eq!(first.key, latest.key);
    send(&mut app, diff_reply(first));
    assert!(app.diff.file().is_none());
    send(&mut app, diff_reply(latest));
    assert!(app.diff.file().is_some());

    let highlight = |request: &StatusDiffRequest| {
        Message::Highlighted(Highlighted {
            target: SyntaxTarget::Status(request.clone()),
            syntax: vec![Vec::new()],
        })
    };
    let now = Instant::now();
    let metrics = RenderMetrics::default();
    assert!(!app.update(highlight(first), now, 8, metrics).changed);
    assert!(app.update(highlight(latest), now, 8, metrics).changed);
}
