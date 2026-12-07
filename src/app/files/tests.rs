use crate::app::diff::{DiffPreview, DiffTarget};
use crate::app::review::{ReviewPath, Target};
use crate::app::style::Palette;
use crate::app::tests::{TestApp, reducer, unopened_settings};
use crate::app::ui::files::*;
use crate::app::{App, Effect, Highlighted, SyntaxTarget, View, review};
use crate::fixture::init_repo;
use crate::paths::RowKind;
use crate::repository::DiffLinePosition;
use crate::repository::DiffLineType;
use crate::repository::FileDiff;
use crate::repository::files::{
    Content, FileCommit, FileLoad as FilesCompletion, Mode, Request, Source,
};
use crate::repository::path::storage_string;
use crate::repository::{Command, DiffLine, DiffOrigin, Hunk};
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;
use ratatui::style::Color;
use std::time::Instant;

fn file_loaded(app: &mut App, path: &[u8], content: Content, slots: usize) -> Vec<Effect> {
    let request = app.files.request.clone();
    let mut update = reducer(app, slots);
    assert!(update.complete_files(FilesCompletion::Loaded {
        request,
        paths: vec![path.to_vec()],
        path: Some(path.to_vec()),
        content,
    }));
    update.effects
}

fn commit(ch: &str, subject: &str) -> FileCommit {
    FileCommit {
        id: ch.repeat(40),
        author: ch.to_uppercase(),
        subject: subject.into(),
    }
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

#[test]
fn tracked_tree_starts_collapsed_and_supports_top_and_end() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let mut app = TestApp::new(dir.path().to_owned(), View::Files, 30, None, None);
    let request = app.files.request.clone();
    reducer(&mut app, 0).complete_files(FilesCompletion::Loaded {
        request,
        paths: vec!["a/nested/file".into(), "a/root".into(), "z/file".into()],
        path: Some("a/nested/file".into()),
        content: Content::Unavailable("test".into()),
    });
    assert!(
        app.files
            .tree
            .rows(0, 100)
            .all(|row| matches!(row.kind, RowKind::Directory { collapsed: true }))
    );
    assert_eq!(app.files.tree.rows(0, 100).count(), 2);
    let key = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE);
    reducer(&mut app, 0).handle_files_key(key('G'));
    assert_eq!(app.files.tree.selection().0, 1);
    reducer(&mut app, 0).handle_files_key(key('g'));
    assert_eq!(app.files.tree.selection().0, 1);
    reducer(&mut app, 0).handle_files_key(key('g'));
    assert_eq!(app.files.tree.selection().0, 0);
    reducer(&mut app, 0).handle_files_key(key('l'));
    assert!(
        app.files.tree.rows(0, 100).any(|row| row.label == b"nested"
            && matches!(row.kind, RowKind::Directory { collapsed: true }))
    );
}

fn finder_key(app: &mut App, code: KeyCode) -> Vec<Effect> {
    let mut update = reducer(app, 1);
    assert!(update.handle_key(KeyEvent::new(code, KeyModifiers::NONE)));
    update.effects
}

fn finder_paths(app: &mut App, paths: &[&[u8]]) {
    let request = app.files.request.clone();
    reducer(app, 0).complete_files(FilesCompletion::Loaded {
        request,
        paths: paths.iter().map(|path| path.to_vec()).collect(),
        path: paths.first().map(|path| path.to_vec()),
        content: Content::Unavailable("test".into()),
    });
}

#[test]
fn finder_opens_collapsed_raw_path_only_on_submit() {
    let mut app = App::new(unopened_settings(), View::Files, Instant::now());
    let target = b"src/Jk/\xff";
    finder_paths(&mut app, &[b"src/Jk/aaa", target]);
    for ch in "/RC/jk/".chars() {
        assert!(finder_key(&mut app, KeyCode::Char(ch)).is_empty());
    }
    assert!(finder_key(&mut app, KeyCode::Down).is_empty());
    // A refresh inserts an earlier hit. The highlighted raw path stays selected.
    finder_paths(&mut app, &[b"src/Jk/000", b"src/Jk/aaa", target]);
    assert!(app.files.tree.selected_file().is_none());
    let effects = finder_key(&mut app, KeyCode::Enter);
    assert!(
        matches!(effects.as_slice(), [Effect::Files(request)] if request.path.as_deref() == Some(target.as_slice()))
    );
    assert_eq!(app.files.tree.selected_file().unwrap().0, target);
}

#[test]
fn finder_cancel_keeps_tree_selection_and_expansion() {
    let mut app = App::new(unopened_settings(), View::Files, Instant::now());
    finder_paths(&mut app, &[b"dir/a", b"dir/b", b"other/deep/c"]);
    finder_key(&mut app, KeyCode::Right);
    finder_key(&mut app, KeyCode::Down);
    let before = app.files.tree.selection();
    let selected = app.files.tree.selected_file().unwrap().0.to_vec();
    for ch in "/deep/c".chars() {
        assert!(finder_key(&mut app, KeyCode::Char(ch)).is_empty());
    }
    assert!(finder_key(&mut app, KeyCode::Backspace).is_empty());
    assert!(finder_key(&mut app, KeyCode::Esc).is_empty());
    assert!(app.modal().is_none());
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
    let mut app = App::new(unopened_settings(), View::Files, Instant::now());
    let request = app.files.request.clone();
    let paths = |names: &[&str]| names.iter().map(|name| name.as_bytes().to_vec()).collect();
    assert!(
        reducer(&mut app, 0).complete_files(FilesCompletion::Loaded {
            request,
            paths: paths(&["a1.txt", "a10.txt", "a2.txt", "z10/run", "z2/run"]),
            path: Some(b"a1.txt".to_vec()),
            content: Content::Unavailable("not selected".into()),
        })
    );
    assert_eq!(app.files.tree.selected_directory(), Some(b"z2".as_slice()));
    let key = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE);
    reducer(&mut app, 0).handle_files_key(key('G'));
    assert_eq!(
        app.files.request.path.as_deref(),
        Some(b"a10.txt".as_slice())
    );
    reducer(&mut app, 0).handle_files_key(key('k'));
    let request = app.files.request.clone();
    assert_eq!(request.path.as_deref(), Some(b"a2.txt".as_slice()));

    // The old visual position now belongs to a different file.
    let old_row = app.files.tree.selection().0;
    let mut update = reducer(&mut app, 0);
    assert!(update.complete_files(FilesCompletion::Loaded {
        request,
        paths: paths(&["a0.txt", "a1.txt", "a10.txt", "a2.txt", "z10/run", "z2/run"]),
        path: Some(b"a2.txt".to_vec()),
        content: Content::Unavailable("selected file".into()),
    }));
    assert!(update.effects.is_empty());
    assert_eq!(app.files.path(), Some("a2.txt"));
    assert_ne!(app.files.tree.selection().0, old_row);
}

#[test]
fn a_reply_for_an_unselected_file_does_not_change_its_notes() {
    let mut app = App::new(unopened_settings(), View::Files, Instant::now());
    let target = Target::source_lines("file10".into(), &["original".into()], 0, 0).unwrap();
    app.review.add("note".into(), target).unwrap();
    let request = app.files.request.clone();
    let mut update = reducer(&mut app, 0);
    assert!(update.complete_files(FilesCompletion::Loaded {
        request,
        paths: vec![b"file10".to_vec(), b"file2".to_vec()],
        path: Some(b"file10".to_vec()),
        content: Content::Unavailable("fallback preview".into()),
    }));
    assert!(matches!(
        update.effects.as_slice(),
        [Effect::Files(request)] if request.path.as_deref() == Some(b"file2".as_slice())
    ));
    assert!(!app.review.notes().first().unwrap().is_stale());
}

#[test]
fn refresh_loads_the_leaf_at_the_previous_visual_position() {
    let mut app = App::new(unopened_settings(), View::Files, Instant::now());
    app.files.tree.replace(
        [b"a", b"b", b"c", b"d"].map(|path| (path.to_vec(), ())),
        crate::paths::Expansion::Collapsed,
    );
    app.files.tree.select_file(b"c");
    let request = app.files.reload();
    assert!(
        reducer(&mut app, 0).complete_files(FilesCompletion::Loaded {
            request,
            paths: vec![b"a".to_vec(), b"b".to_vec(), b"d".to_vec()],
            path: Some(b"a".to_vec()),
            content: Content::Unavailable("fallback file".into()),
        })
    );
    assert_eq!(app.files.tree.selection(), (2, 3));
    assert_eq!(app.files.request.path.as_deref(), Some(b"d".as_slice()));
    assert!(app.files.path().is_none());
}

#[test]
fn line_notes_work_in_every_diff_view() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let mut app = TestApp::new(dir.path().to_owned(), View::Status, 30, None, None);
    let diff = FileDiff {
        hunks: vec![Hunk {
            header_hash: 42,
            lines: vec![
                DiffLine {
                    line_type: DiffLineType::Header,
                    content: "@@ -1 +1 @@".into(),
                    ..Default::default()
                },
                DiffLine {
                    line_type: DiffLineType::Add,
                    content: "new".into(),
                    position: DiffLinePosition {
                        old_lineno: None,
                        new_lineno: Some(1),
                    },
                },
            ],
        }],
        lines: 2,
        ..Default::default()
    };
    let status = crate::app::tests::loaded_status_diff("a", diff.clone());
    let history = DiffPreview::loaded(
        DiffTarget::Commit {
            revision: 0,
            id: "a".repeat(40),
            path: "a".into(),
        },
        diff.clone(),
    );
    for (view, preview) in [(View::Status, status), (View::History, history)] {
        app.view = view;
        app.diff.open(preview);
        app.diff.selected = 1;
        assert!(reducer(&mut app, 0).open_note());
        assert!(matches!(
            app.foreground.take_note_editor().unwrap().target,
            Target::Lines { lines, .. } if lines.location().1.bounds() == (1, 1)
        ));
    }
    app.view = View::Files;
    app.files.request.mode = Mode::History;
    app.files.source_focus = true;
    let effects = file_loaded(
        &mut app,
        b"a",
        Content::History(vec![commit("a", "subject")]),
        1,
    );
    let (revision, id, path) = queued_history_diff(effects);
    assert!(reducer(&mut app, 0).complete_file_history_diff(revision, &id, &path, Ok(diff)));
    app.files.set_selected(1);
    reducer(&mut app, 0).handle_files_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
    let editor = app.foreground.note_editor_mut().unwrap();
    assert!(
        matches!(&editor.target, Target::Lines { path: ReviewPath::Commit { id, path }, lines } if id == &"a".repeat(40) && path == "a" && lines.location().1.bounds() == (1, 1))
    );
    editor.replace_text("line feedback".into());
    reducer(&mut app, 0).handle_note_editor_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_ne!(app.matching_note_ids().len(), 0);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
    terminal
        .draw(|frame| {
            app.draw_source_view(frame, frame.area(), &Palette::for_test());
        })
        .unwrap();
    let text = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect::<String>();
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
    let mut app = TestApp::new(
        dir.path().to_owned(),
        View::Files,
        30,
        None,
        Some(command.to_string_lossy().into_owned()),
    );
    app.review
        .add(
            "feedback".into(),
            Target::File {
                path: ReviewPath::Status("a".into()),
            },
        )
        .unwrap();
    app.reduce(|reducer| {
        reducer.handle_files_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    });
    app.complete_clipboard();
    assert!(!app.review.dirty());
    assert_eq!(
        std::fs::read_to_string(command.with_extension("output")).unwrap(),
        review::markdown(app.review.draft()).unwrap()
    );
    app.review
        .add(
            "more".into(),
            Target::File {
                path: ReviewPath::Status("b".into()),
            },
        )
        .unwrap();
    app.settings.clipboard = "/bin/false".into();
    app.copy_review();
    assert!(app.review.dirty());
    assert!(app.chrome.message.as_deref().unwrap().contains("clipboard"));
}

#[test]
fn source_range_notes_mark_every_line_and_render_multiline_text() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let mut app = TestApp::new(dir.path().to_owned(), View::Files, 30, None, None);
    let lines = vec!["one".into(), "two".into(), "three".into()];
    let target = Target::source_lines("a".into(), &lines, 0, 1).unwrap();
    file_loaded(
        &mut app,
        b"a",
        Content::Source(Source {
            lines,
            text: "one\ntwo\nthree".into(),
            snapshot: 1,
        }),
        0,
    );
    app.review
        .add("first comment line\nsecond comment line".into(), target)
        .unwrap();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
    let palette = Palette::for_test();
    terminal
        .draw(|frame| app.draw_source_view(frame, frame.area(), &palette))
        .unwrap();
    let buffer = terminal.backend().buffer();
    assert_eq!(buffer[(39, 1)].symbol(), "│");
    assert_eq!(buffer[(39, 2)].symbol(), "│");
    assert_eq!(buffer[(39, 1)].fg, palette.comment);
    let text = buffer
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect::<String>();
    assert!(text.contains("Comment on lines 1–2"));
    assert!(text.contains("second comment line"));
}

#[test]
fn stale_source_and_highlight_cannot_replace_selection() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let mut app = TestApp::new(dir.path().to_owned(), View::Status, 30, None, None);
    app.files.request = Request {
        revision: 2,
        path: Some("new".into()),
        mode: Mode::Source,
    };
    let stale = Request {
        revision: 1,
        path: Some("old".into()),
        mode: Mode::Source,
    };
    assert!(
        !reducer(&mut app, 0).complete_files(FilesCompletion::Loaded {
            request: stale.clone(),
            paths: vec![],
            path: Some("old".into()),
            content: Content::Source(Source {
                lines: vec!["old".into()],
                text: "old".into(),
                snapshot: 1
            })
        })
    );
    assert!(!reducer(&mut app, 0).apply_syntax(Highlighted {
        target: SyntaxTarget::Source {
            request: stale,
            path: "old".into(),
            snapshot: 1,
        },
        syntax: vec![]
    }));
    assert_eq!(app.files.path(), None);
}

#[test]
fn source_highlight_requires_the_latest_request_exact_path_and_snapshot() {
    let mut app = App::new(unopened_settings(), View::Files, Instant::now());
    let raw = [b'a', 0xff];
    let content = |snapshot| {
        Content::Source(Source {
            lines: vec!["data".into()],
            text: "data".into(),
            snapshot,
        })
    };
    let request = app.files.reload();
    file_loaded(&mut app, &raw, content(1), 0);
    let stored = storage_string(&raw);
    assert_eq!(app.files.path(), Some(stored.as_str()));
    let highlighted = |request, path, snapshot| Highlighted {
        target: SyntaxTarget::Source {
            request,
            path,
            snapshot,
        },
        syntax: vec![Vec::new()],
    };
    assert!(!reducer(&mut app, 0).apply_syntax(highlighted(
        request.clone(),
        stored.into_bytes(),
        1
    )));
    assert!(!reducer(&mut app, 0).apply_syntax(highlighted(request.clone(), raw.to_vec(), 2)));
    let mut wrong_request = request.clone();
    wrong_request.path = Some(b"different".to_vec());
    assert!(!reducer(&mut app, 0).apply_syntax(highlighted(wrong_request, raw.to_vec(), 1)));
    assert!(reducer(&mut app, 0).apply_syntax(highlighted(request.clone(), raw.to_vec(), 1)));
    assert_eq!(app.files.source().unwrap().syntax.len(), 1);

    let latest = app.files.reload();
    assert_eq!(latest.path.as_deref(), Some(raw.as_slice()));
    assert!(!reducer(&mut app, 0).apply_syntax(highlighted(latest.clone(), raw.to_vec(), 1)));
    file_loaded(&mut app, &raw, content(1), 0);
    assert!(!reducer(&mut app, 0).apply_syntax(highlighted(request, raw.to_vec(), 1)));
    assert!(app.files.source().unwrap().syntax.is_empty());
    assert!(reducer(&mut app, 0).apply_syntax(highlighted(latest, raw.to_vec(), 1)));
}

#[test]
fn source_refresh_clamps_the_saved_row_and_preserves_horizontal_scroll() {
    let mut app = App::new(unopened_settings(), View::Files, Instant::now());
    let content = |len| {
        Content::Source(Source {
            lines: vec!["source".into(); len],
            text: "source\n".repeat(len),
            snapshot: 1,
        })
    };
    file_loaded(&mut app, b"a", content(12), 0);
    app.files.source_focus = true;
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    assert!(reducer(&mut app, 0).handle_files_key(key(KeyCode::PageDown)));
    assert!(reducer(&mut app, 0).handle_files_key(key(KeyCode::Char('l'))));
    assert_eq!((app.files.selected(), app.files.horizontal()), (10, 4));
    app.files.visual = Some(2);
    assert!(!reducer(&mut app, 0).request_status_refresh());
    file_loaded(&mut app, b"a", content(3), 0);
    assert_eq!((app.files.selected(), app.files.horizontal()), (2, 4));
    assert_eq!(app.files.visual, None);
}

#[test]
fn unavailable_source_keeps_its_file_note_target_but_cannot_accept_syntax() {
    let mut app = App::new(unopened_settings(), View::Files, Instant::now());
    let request = app.files.reload();
    app.files.source_focus = true;
    let error = "binary content; file notes only";
    file_loaded(&mut app, b"binary", Content::Unavailable(error.into()), 0);
    assert_eq!(app.files.message(), Some(error));
    assert!(app.files.source().is_none());
    assert!(
        !app.files
            .apply_source_syntax(&request, b"binary", 1, vec![])
    );
    assert!(!reducer(&mut app, 0).open_source_note(false));
    assert!(reducer(&mut app, 0).open_source_note(true));
    assert!(
        matches!(&app.foreground.note_editor().unwrap().target, Target::SourceFile { path } if path == "binary")
    );
}

#[test]
fn file_history_navigation_rejects_obsolete_diffs_and_returns_to_tree() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path());
    let mut app = TestApp::new(dir.path().to_owned(), View::Files, 30, None, None);
    app.files.request.mode = Mode::History;
    let effects = file_loaded(
        &mut app,
        b"a",
        Content::History(vec![commit("a", "new"), commit("b", "old")]),
        1,
    );
    let (obsolete, old_id, _) = queued_history_diff(effects);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let mut update = reducer(&mut app, 1);
    update.handle_files_key(key(KeyCode::Char('j')));
    let (revision, id, path) = queued_history_diff(update.effects);
    assert_eq!(app.files.history_selected(), 1);
    let error = |message| {
        Err(rootcause::Report::new(
            crate::repository::RepositoryError::Operation(message),
        ))
    };
    assert!(!reducer(&mut app, 0).complete_file_history_diff(
        obsolete,
        &id,
        &path,
        error("obsolete")
    ));
    assert!(!reducer(&mut app, 0).complete_file_history_diff(
        revision,
        &old_id,
        &path,
        error("wrong commit")
    ));
    assert!(!reducer(&mut app, 0).complete_file_history_diff(
        revision,
        &id,
        "other",
        error("wrong path")
    ));
    assert!(app.files.history_error().is_none());
    assert!(reducer(&mut app, 0).complete_file_history_diff(
        revision,
        &id,
        &path,
        error("current error")
    ));
    assert_eq!(app.files.history_error(), Some("current error"));
    assert!(!reducer(&mut app, 0).complete_file_history_diff(
        revision,
        &id,
        &path,
        Ok(FileDiff::default())
    ));
    assert!(!app.files.apply_history_syntax(revision, &id, &path, vec![]));
    let backend = ratatui::backend::TestBackend::new(100, 20);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| app.draw_test(frame, &mut crate::app::RenderState::default()))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text = buffer
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect::<String>();
    assert!(text.contains("File history"));
    assert!(!text.contains("Tracked files"));
    assert!(text.contains("current error"));
    let palette = Palette::for_test();
    assert_eq!(buffer[(2, 3)].fg, palette.muted);
    assert_eq!(buffer[(11, 3)].fg, Color::Reset);
    assert_eq!(buffer[(16, 3)].fg, palette.muted);
    assert_eq!(buffer[(1, 4)].bg, palette.selection);
    reducer(&mut app, 0).handle_files_key(key(KeyCode::Tab));
    assert!(app.files.source_focus);
    reducer(&mut app, 0).handle_files_key(key(KeyCode::Esc));
    assert_eq!(app.files.request.mode, Mode::History);
    reducer(&mut app, 0).handle_files_key(key(KeyCode::Esc));
    assert_eq!(app.files.request.mode, Mode::Source);
    assert_eq!(app.files.tree.selected_file().unwrap().0, b"a");
}

#[test]
fn denied_history_selection_retires_old_target_without_publishing_a_revision() {
    let mut app = App::new(unopened_settings(), View::Files, Instant::now());
    app.files.request.mode = Mode::History;
    let effects = file_loaded(
        &mut app,
        b"a",
        Content::History(vec![commit("a", "new"), commit("b", "old")]),
        1,
    );
    let (first, id, path) = queued_history_diff(effects);
    let key = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE);
    let mut update = reducer(&mut app, 0);
    assert!(update.handle_files_key(key('j')));
    assert!(update.effects.is_empty());
    assert_eq!(
        app.files.history_error(),
        Some("Repository queue full; press R to retry")
    );
    assert!(!reducer(&mut app, 0).complete_file_history_diff(
        first,
        &id,
        &path,
        Ok(FileDiff::default())
    ));
    let (denied_id, _) = app.files.selected_history_commit().unwrap();
    let denied_id = denied_id.to_owned();
    assert!(!reducer(&mut app, 0).complete_file_history_diff(
        first.wrapping_add(1),
        &denied_id,
        &path,
        Ok(FileDiff::default())
    ));

    let mut update = reducer(&mut app, 1);
    assert!(update.handle_files_key(key('k')));
    let (latest, latest_id, latest_path) = queued_history_diff(update.effects);
    assert_eq!(
        (latest, &latest_id, &latest_path),
        (first.wrapping_add(1), &id, &path)
    );
    assert!(app.files.history_error().is_none());
    assert!(!reducer(&mut app, 0).complete_file_history_diff(
        first,
        &id,
        &path,
        Ok(FileDiff::default())
    ));
    assert!(!app.files.apply_history_syntax(latest, &id, &path, vec![]));
    assert!(reducer(&mut app, 0).complete_file_history_diff(
        latest,
        &id,
        &path,
        Ok(FileDiff::default())
    ));
    assert!(!reducer(&mut app, 0).complete_file_history_diff(
        latest,
        &id,
        &path,
        Ok(FileDiff::default())
    ));
    assert!(!app.files.apply_history_syntax(first, &id, &path, vec![]));
    assert!(!app.files.apply_history_syntax(latest, &id, "other", vec![]));
    assert!(
        !app.files
            .apply_history_syntax(latest, &denied_id, &path, vec![])
    );
    assert!(
        app.files
            .apply_history_syntax(latest, &id, &path, vec![Vec::new()])
    );
    assert_eq!(app.files.history_diff().unwrap().syntax.len(), 1);
}

#[test]
fn status_reload_retires_ready_history_diff_and_restores_its_list_cursor() {
    let mut app = App::new(unopened_settings(), View::Files, Instant::now());
    app.files.request.mode = Mode::History;
    let history = || Content::History(vec![commit("a", "new"), commit("b", "old")]);
    queued_history_diff(file_loaded(&mut app, b"a", history(), 1));
    let mut update = reducer(&mut app, 1);
    assert!(update.handle_files_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)));
    let (revision, id, path) = queued_history_diff(update.effects);
    assert!(reducer(&mut app, 0).complete_file_history_diff(
        revision,
        &id,
        &path,
        Ok(FileDiff::default())
    ));
    assert!(app.files.history_diff().is_some());

    // Files still invalidates its preview even when the status command is denied.
    let mut update = reducer(&mut app, 0);
    assert!(!update.request_status_refresh());
    assert!(
        matches!(update.effects.as_slice(), [Effect::Files(request)] if request.path.as_deref() == Some(b"a"))
    );
    assert_eq!(app.files.message(), Some("Loading"));
    assert!(app.files.history_diff().is_none());
    assert!(!app.files.apply_history_syntax(revision, &id, &path, vec![]));
    let (latest, latest_id, latest_path) =
        queued_history_diff(file_loaded(&mut app, b"a", history(), 1));
    assert_eq!(app.files.history_selected(), 1);
    assert_eq!((latest_id, latest_path), (id.clone(), path.clone()));
    assert_ne!(revision, latest);
    assert!(!reducer(&mut app, 0).complete_file_history_diff(
        revision,
        &id,
        &path,
        Ok(FileDiff::default())
    ));
    assert!(reducer(&mut app, 0).complete_file_history_diff(
        latest,
        &id,
        &path,
        Ok(FileDiff::default())
    ));
}

#[test]
fn source_projection_limits_columns_and_sanitizes_controls() {
    let text = format!("{}\u{1b}bad", "x".repeat(100_000));
    let palette = Palette::for_test();
    let spans = source_spans(&text, &[], 10, 20, Color::Reset, &palette);
    assert_eq!(spans.len(), 20);
    assert_eq!(
        source_spans("a\u{1b}b", &[], 0, 10, Color::Reset, &palette)
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>(),
        "ab"
    );
}
