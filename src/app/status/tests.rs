use crate::app::{
    App, Effect, Input, Message, RenderMetrics, RepositoryMessage, View, tests::unopened_settings,
};
use crate::repository::{
    Command, Completion, DiffKey, EditAction, FileDiff, FileEdit, Mutation, RevertStatus,
    StatusDiff, StatusItem, StatusItemType,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::Instant;

fn send(app: &mut App, message: Message) -> Vec<Effect> {
    app.update(message, Instant::now(), 8, RenderMetrics::default())
        .effects
}

fn press(app: &mut App, code: KeyCode) -> Vec<Effect> {
    let key = KeyEvent::new(code, KeyModifiers::NONE);
    send(app, Message::Input(Input::Key(key)))
}

fn unstaged(path: &str) -> DiffKey {
    DiffKey {
        path: path.into(),
        staged: false,
    }
}

fn diff_reply(path: &str) -> Message {
    Message::Repository(RepositoryMessage::Completed(Completion::Diff {
        generation: 1,
        key: unstaged(path),
        result: Ok(StatusDiff {
            diff: FileDiff::default(),
            stage_snapshot: None,
            discard_snapshot: None,
        }),
    }))
}

fn requested_diff(effects: &[Effect]) -> Option<&DiffKey> {
    effects.iter().find_map(|effect| match effect {
        Effect::Repository(Command::Diff { key, .. }) => Some(key),
        _ => None,
    })
}

#[test]
fn tree_moves_with_h_and_l_keep_the_preview_on_the_file_enter_stages() {
    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    send(&mut app, Message::Start);
    let unstaged_items = ["dir/a.txt", "dir/b.txt"]
        .map(|path| StatusItem {
            path: path.into(),
            status: StatusItemType::Modified,
        })
        .into();
    send(
        &mut app,
        Message::Repository(RepositoryMessage::Completed(Completion::Status {
            head: "main".into(),
            generation: 1,
            unstaged: unstaged_items,
            staged: Vec::new(),
            revert: RevertStatus::None,
        })),
    );
    let effects = press(&mut app, KeyCode::Char('G'));
    assert_eq!(requested_diff(&effects), Some(&unstaged("dir/b.txt")));
    send(&mut app, diff_reply("dir/b.txt"));
    assert!(app.diff.file.is_some());

    // To the directory: no file is selected, so no file's diff is shown.
    assert!(press(&mut app, KeyCode::Char('h')).is_empty());
    assert!(app.diff.key.is_none());
    assert!(app.diff.file.is_none());
    // Collapsing and expanding the directory keeps the selection, so nothing is requested.
    assert!(press(&mut app, KeyCode::Char('h')).is_empty());
    assert!(press(&mut app, KeyCode::Char('l')).is_empty());

    let effects = press(&mut app, KeyCode::Char('l'));
    assert_eq!(requested_diff(&effects), Some(&unstaged("dir/a.txt")));
    assert_eq!(app.diff.key, Some(unstaged("dir/a.txt")));
    send(&mut app, diff_reply("dir/b.txt"));
    assert!(
        app.diff.file.is_none(),
        "the previous file's diff is obsolete"
    );
    send(&mut app, diff_reply("dir/a.txt"));
    assert!(app.diff.file.is_some());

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
