use crate::app::review::{ReviewPath, Target};
use crate::app::style::Palette;
use crate::app::tests::{
    TestApp, added_line, buffer_text, header_line, key, one_hunk, reducer, unopened_settings,
};
use crate::app::{App, Effect, Highlighted, SyntaxTarget, View, review};
use crate::fixture::init_repo;
use crate::paths::RowKind;
use crate::repository::FileDiff;
use crate::repository::files::{Content, FileCommit, FileLoad as FilesCompletion, Mode, Source};
use crate::repository::path::storage_string;
use crate::repository::{Command, DiffOrigin};
use crossterm::event::KeyCode::{self, Char};
use ratatui::{Terminal, backend::TestBackend};
use std::time::Instant;

fn files_app() -> App {
    App::new(unopened_settings(), View::Files, Instant::now())
}

/// Answer current Files request with tracked `paths`, showing `path`.
fn load(app: &mut App, paths: &[&[u8]], path: &[u8], content: Content) -> Vec<Effect> {
    let request = app.files.request.clone();
    let mut update = reducer(app, 1);
    assert!(update.complete_files(FilesCompletion::Loaded {
        request,
        paths: paths.iter().map(|path| path.to_vec()).collect(),
        path: Some(path.to_vec()),
        content,
    }));
    update.effects
}

fn unavailable() -> Content {
    Content::Unavailable("unavailable".into())
}

fn source(lines: &[&str]) -> Content {
    Content::Source(Source {
        lines: lines.iter().map(|&line| line.to_owned()).collect(),
        text: lines.join("\n"),
        snapshot: 1,
    })
}

fn commit(ch: &str, subject: &str) -> FileCommit {
    FileCommit {
        id: ch.repeat(40),
        author: ch.to_uppercase(),
        subject: subject.into(),
    }
}

/// Files showing the history of `a`, two commits long.
fn file_history() -> (App, Vec<Effect>) {
    let mut app = files_app();
    app.files.request.mode = Mode::History;
    let history = Content::History(vec![commit("a", "new"), commit("b", "old")]);
    let effects = load(&mut app, &[b"a"], b"a", history);
    (app, effects)
}

fn queued_history_diff(effects: Vec<Effect>) -> (u64, String, String) {
    let mut effects = effects.into_iter().filter_map(|effect| {
        if let Effect::Repository(Command::CommitFileDiff {
            origin: DiffOrigin::FileHistory,
            revision,
            id,
            path,
        }) = effect
        {
            return Some((revision, id, path));
        }
        None
    });
    let request = effects.next().expect("file history diff command");
    assert!(effects.next().is_none());
    request
}

fn draw(app: &App) -> String {
    let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
    terminal
        .draw(|frame| app.draw_source_view(frame, frame.area(), &Palette::for_test()))
        .unwrap();
    buffer_text(terminal.backend().buffer())
}

fn finder_key(app: &mut App, code: KeyCode) -> Vec<Effect> {
    let mut update = reducer(app, 1);
    assert!(update.handle_key(key(code)));
    update.effects
}

#[test]
fn tracked_tree_starts_collapsed() {
    let mut app = files_app();
    load(
        &mut app,
        &[b"a/nested/file", b"a/root", b"z/file"],
        b"a/nested/file",
        unavailable(),
    );
    assert!(
        app.files
            .tree
            .rows(0, 100)
            .all(|row| matches!(row.kind, RowKind::Directory { collapsed: true }))
    );
    assert_eq!(app.files.tree.rows(0, 100).count(), 2);
    reducer(&mut app, 0).handle_key(key(Char('l')));
    assert!(
        app.files.tree.rows(0, 100).any(|row| row.label == b"nested"
            && matches!(row.kind, RowKind::Directory { collapsed: true }))
    );
}

#[test]
fn tracked_tree_jumps_to_top_and_end() {
    let mut app = files_app();
    load(&mut app, &[b"a/file", b"z/file"], b"a/file", unavailable());
    reducer(&mut app, 0).handle_key(key(Char('G')));
    assert_eq!(app.files.tree.selection().0, 1);
    reducer(&mut app, 0).handle_key(key(Char('g')));
    assert_eq!(app.files.tree.selection().0, 1);
    reducer(&mut app, 0).handle_key(key(Char('g')));
    assert_eq!(app.files.tree.selection().0, 0);
}

#[test]
fn finder_opens_collapsed_raw_path_only_on_submit() {
    let mut app = files_app();
    let target = b"src/Jk/\xff";
    load(
        &mut app,
        &[b"src/Jk/aaa", target],
        b"src/Jk/aaa",
        unavailable(),
    );
    for ch in "/RC/jk/".chars() {
        assert!(finder_key(&mut app, Char(ch)).is_empty());
    }
    assert!(finder_key(&mut app, KeyCode::Down).is_empty());
    // Refresh inserts earlier hit. Highlighted raw path stays selected.
    load(
        &mut app,
        &[b"src/Jk/000", b"src/Jk/aaa", target],
        b"src/Jk/000",
        unavailable(),
    );
    assert!(app.files.tree.selected_file().is_none());
    let effects = finder_key(&mut app, KeyCode::Enter);
    assert!(
        matches!(effects.as_slice(), [Effect::Files(request)] if request.path.as_deref() == Some(target.as_slice()))
    );
    assert_eq!(app.files.tree.selected_file().unwrap().0, target);
}

#[test]
fn finder_cancel_keeps_tree_selection_and_expansion() {
    let mut app = files_app();
    load(
        &mut app,
        &[b"dir/a", b"dir/b", b"other/deep/c"],
        b"dir/a",
        unavailable(),
    );
    finder_key(&mut app, KeyCode::Right);
    finder_key(&mut app, KeyCode::Down);
    let before = app.files.tree.selection();
    let selected = app.files.tree.selected_file().unwrap().0.to_vec();
    for ch in "/deep/c".chars() {
        assert!(finder_key(&mut app, Char(ch)).is_empty());
    }
    assert!(finder_key(&mut app, KeyCode::Backspace).is_empty());
    assert!(finder_key(&mut app, KeyCode::Esc).is_empty());
    assert!(!app.modal_open());
    assert_eq!(app.files.tree.selection(), before);
    assert_eq!(app.files.tree.selected_file().unwrap().0, selected);
    assert!(
        app.files
            .tree
            .rows(0, 100)
            .any(|row| matches!(row.kind, RowKind::Directory { collapsed: true }))
    );
}

#[test]
fn natural_navigation_keeps_the_selected_file_when_refresh_reorders_rows() {
    let mut app = files_app();
    load(
        &mut app,
        &[b"a1.txt", b"a10.txt", b"a2.txt", b"z10/run", b"z2/run"],
        b"a1.txt",
        unavailable(),
    );
    assert_eq!(app.files.tree.selected_directory(), Some(b"z2".as_slice()));
    reducer(&mut app, 0).handle_files_key(key(Char('G')));
    assert_eq!(
        app.files.request.path.as_deref(),
        Some(b"a10.txt".as_slice())
    );
    reducer(&mut app, 0).handle_files_key(key(Char('k')));
    assert_eq!(
        app.files.request.path.as_deref(),
        Some(b"a2.txt".as_slice())
    );

    // Old visual position now belongs to different file.
    let old_row = app.files.tree.selection().0;
    let effects = load(
        &mut app,
        &[
            b"a0.txt", b"a1.txt", b"a10.txt", b"a2.txt", b"z10/run", b"z2/run",
        ],
        b"a2.txt",
        unavailable(),
    );
    assert!(effects.is_empty());
    assert_eq!(app.files.path(), Some("a2.txt"));
    assert_ne!(app.files.tree.selection().0, old_row);
}

#[test]
fn a_reply_for_an_unselected_file_does_not_change_its_notes() {
    let mut app = files_app();
    let target = Target::source_lines("file10".into(), &["original".into()], 0, 0).unwrap();
    app.review.add("note".into(), target);
    let effects = load(&mut app, &[b"file10", b"file2"], b"file10", unavailable());
    assert!(matches!(
        effects.as_slice(),
        [Effect::Files(request)] if request.path.as_deref() == Some(b"file2".as_slice())
    ));
    assert!(!app.review.notes().first().unwrap().is_stale());
}

#[test]
fn refresh_loads_the_leaf_at_the_previous_visual_position() {
    let mut app = files_app();
    app.files.tree.replace(
        [b"a", b"b", b"c", b"d"].map(|path| (path.to_vec(), ())),
        crate::paths::Expansion::Collapsed,
    );
    app.files.tree.select_file(b"c");
    app.files.reload();
    load(&mut app, &[b"a", b"b", b"d"], b"a", unavailable());
    assert_eq!(app.files.tree.selection(), (2, 3));
    assert_eq!(app.files.request.path.as_deref(), Some(b"d".as_slice()));
    assert!(app.files.path().is_none());
}

#[test]
fn file_history_diff_accepts_line_notes() {
    let mut app = files_app();
    app.files.request.mode = Mode::History;
    app.files.source_focus = true;
    let history = Content::History(vec![commit("a", "subject")]);
    let (revision, id, path) = queued_history_diff(load(&mut app, &[b"a"], b"a", history));
    let diff = one_hunk(vec![header_line("@@ -1 +1 @@"), added_line(1, "new")]);
    assert!(reducer(&mut app, 0).complete_file_history_diff(revision, &id, &path, Ok(diff)));
    app.files.set_selected(1);
    reducer(&mut app, 0).handle_files_key(key(Char('n')));
    let editor = app.foreground.note_editor_mut().unwrap();
    assert!(
        matches!(&editor.target, Target::Lines { path: ReviewPath::Commit { id, path }, lines } if id == &"a".repeat(40) && path == "a" && lines.location().1.bounds() == (1, 1))
    );
    editor.replace_text("line feedback".into());
    reducer(&mut app, 0).handle_note_editor_key(key(KeyCode::Enter));
    let text = draw(&app);
    assert!(text.contains("Comment on line 1"));
    assert!(text.contains("line feedback"));
}

#[test]
fn copy_exports_directly_and_preserves_dirty_notes_on_failure() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let command = dir.path().join("clipboard");
    std::fs::write(&command, "#!/bin/sh\ncat > \"$0.output\"\n").unwrap();
    std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut app = TestApp::new(dir.path().to_owned(), View::Files);
    app.settings.clipboard = command.to_string_lossy().into_owned();
    app.review.add(
        "feedback".into(),
        Target::File {
            path: ReviewPath::Status("a".into()),
        },
    );
    app.reduce(|reducer| {
        reducer.handle_files_key(key(Char('y')));
    });
    app.complete_clipboard();
    assert!(!app.review.dirty());
    assert_eq!(
        std::fs::read_to_string(command.with_extension("output")).unwrap(),
        review::markdown(app.review.draft()).unwrap()
    );
    app.review.add(
        "more".into(),
        Target::File {
            path: ReviewPath::Status("b".into()),
        },
    );
    app.settings.clipboard = "/bin/false".into();
    app.copy_review();
    assert!(app.review.dirty());
    assert!(app.chrome.message().unwrap().contains("clipboard"));
}

#[test]
fn source_range_note_renders_its_multiline_text() {
    let mut app = files_app();
    let lines = ["one", "two", "three"];
    let target = Target::source_lines("a".into(), &lines.map(String::from), 0, 1).unwrap();
    load(&mut app, &[b"a"], b"a", source(&lines));
    app.review
        .add("first comment line\nsecond comment line".into(), target);
    let text = draw(&app);
    assert!(text.contains("Comment on lines 1–2"));
    assert!(text.contains("second comment line"));
}

#[test]
fn source_replies_must_match_the_latest_request() {
    let mut app = files_app();
    let raw = [b'a', 0xff];
    let old = app.files.reload();
    load(&mut app, &[&raw], &raw, source(&["old"]));
    let latest = app.files.reload();
    assert!(
        !reducer(&mut app, 0).complete_files(FilesCompletion::Loaded {
            request: old.clone(),
            paths: vec![raw.to_vec()],
            path: Some(raw.to_vec()),
            content: source(&["stale"]),
        })
    );
    load(&mut app, &[&raw], &raw, source(&["new"]));
    let stored = storage_string(&raw);
    assert_eq!(app.files.path(), Some(stored.as_str()));

    let highlighted = |request, path: &[u8]| Highlighted {
        target: SyntaxTarget::Source {
            request,
            path: path.to_vec(),
            snapshot: 1,
        },
        syntax: vec![Vec::new()],
    };
    assert!(!reducer(&mut app, 0).apply_syntax(highlighted(old, &raw)));
    assert!(!reducer(&mut app, 0).apply_syntax(highlighted(latest.clone(), stored.as_bytes())));
    assert!(reducer(&mut app, 0).apply_syntax(highlighted(latest, &raw)));
    assert_eq!(app.files.source().unwrap().syntax.len(), 1);
}

#[test]
fn source_refresh_clamps_the_saved_row_and_preserves_horizontal_scroll() {
    let mut app = files_app();
    load(&mut app, &[b"a"], b"a", source(&["source"; 12]));
    app.files.source_focus = true;
    assert!(reducer(&mut app, 0).handle_files_key(key(KeyCode::PageDown)));
    assert!(reducer(&mut app, 0).handle_files_key(key(Char('l'))));
    assert_eq!((app.files.selected(), app.files.horizontal()), (10, 4));
    app.files.visual = Some(2);
    assert!(!reducer(&mut app, 0).request_status_refresh());
    load(&mut app, &[b"a"], b"a", source(&["source"; 3]));
    assert_eq!((app.files.selected(), app.files.horizontal()), (2, 4));
    assert_eq!(app.files.visual, None);
}

#[test]
fn reload_keeps_the_source_row() {
    let mut app = files_app();
    load(&mut app, &[b"a"], b"a", source(&["source"; 12]));
    app.files.source_focus = true;
    assert!(reducer(&mut app, 0).handle_files_key(key(KeyCode::PageDown)));
    assert!(reducer(&mut app, 0).handle_files_key(key(Char('R'))));
    load(&mut app, &[b"a"], b"a", source(&["source"; 12]));
    assert_eq!(app.files.selected(), 10);
}

#[test]
fn unavailable_source_keeps_its_file_note_target() {
    let mut app = files_app();
    app.files.reload();
    app.files.source_focus = true;
    let error = "binary content; file notes only";
    load(
        &mut app,
        &[b"binary"],
        b"binary",
        Content::Unavailable(error.into()),
    );
    assert_eq!(app.files.message(), Some(error));
    assert!(app.files.source().is_none());
    assert!(!reducer(&mut app, 0).open_source_note(false));
    assert!(reducer(&mut app, 0).open_source_note(true));
    assert!(
        matches!(&app.foreground.note_editor().unwrap().target, Target::SourceFile { path } if path == "binary")
    );
}

#[test]
fn file_history_steps_back_to_the_tree() {
    let (mut app, _) = file_history();
    reducer(&mut app, 1).handle_files_key(key(Char('j')));
    assert_eq!(app.files.history_selected(), 1);
    let text = draw(&app);
    assert!(text.contains("File history"));
    assert!(!text.contains("Tracked files"));
    reducer(&mut app, 0).handle_files_key(key(KeyCode::Tab));
    assert!(app.files.source_focus);
    reducer(&mut app, 0).handle_files_key(key(KeyCode::Esc));
    assert_eq!(app.files.request.mode, Mode::History);
    reducer(&mut app, 0).handle_files_key(key(KeyCode::Esc));
    assert_eq!(app.files.request.mode, Mode::Source);
    assert_eq!(app.files.tree.selected_file().unwrap().0, b"a");
}

#[test]
fn file_history_shows_only_the_current_diff_error() {
    let (mut app, effects) = file_history();
    let (obsolete, _, _) = queued_history_diff(effects);
    let mut update = reducer(&mut app, 1);
    update.handle_files_key(key(Char('j')));
    let (revision, id, path) = queued_history_diff(update.effects);
    let error = |message| {
        Err(rootcause::Report::new(
            crate::repository::RepositoryError::Operation(message),
        ))
    };
    assert!(!reducer(&mut app, 0).complete_file_history_diff(
        obsolete,
        &id,
        &path,
        error("obsolete error")
    ));
    assert!(app.files.history_error().is_none());
    assert!(reducer(&mut app, 0).complete_file_history_diff(
        revision,
        &id,
        &path,
        error("current error")
    ));
    assert!(draw(&app).contains("current error"));
}

#[test]
fn file_history_selection_reports_a_full_queue() {
    let (mut app, _) = file_history();
    assert!(reducer(&mut app, 0).handle_files_key(key(Char('j'))));
    assert_eq!(
        app.files.history_error(),
        Some("Repository queue full; press R to retry")
    );
}

#[test]
fn status_refresh_keeps_the_file_history_cursor() {
    let (mut app, _) = file_history();
    let mut update = reducer(&mut app, 1);
    assert!(update.handle_files_key(key(Char('j'))));
    let (revision, id, path) = queued_history_diff(update.effects);
    assert!(reducer(&mut app, 0).complete_file_history_diff(
        revision,
        &id,
        &path,
        Ok(FileDiff::default())
    ));

    // Files still invalidates its preview even when status command is denied.
    let mut update = reducer(&mut app, 0);
    assert!(!update.request_status_refresh());
    assert!(matches!(update.effects.as_slice(), [Effect::Files(_)]));
    assert!(app.files.history_diff().is_none());
    let history = Content::History(vec![commit("a", "new"), commit("b", "old")]);
    let (_, latest_id, _) = queued_history_diff(load(&mut app, &[b"a"], b"a", history));
    assert_eq!(app.files.history_selected(), 1);
    assert_eq!(latest_id, id);
}
