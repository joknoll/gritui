use crate::app::history::HistoryFocus;
use crate::app::style::Palette;
use crate::app::tests::reducer;
use crate::app::ui::history::commit::*;
use crate::app::update::Reducer;
use crate::app::{App, Effect, SyntaxJob, SyntaxTarget};
use crate::repository::Completion;
use crate::repository::DiffOrigin;
use crate::repository::FileDiff;
use crate::repository::RepositoryError;
use crossterm::event::KeyCode;
use rootcause::Report;
use std::time::Instant;

use crate::app::history::tests::{app, entry, render};
use crate::app::tests::key;

#[test]
fn history_details_focus_scroll_and_file_selection_survive_reentry() {
    let (_temp, mut app) = app();
    app.history.detail.tree.select_file(b"file-20.rs");
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Enter)));
    assert_eq!(app.history.detail.focus, HistoryFocus::Files);
    let rendered = render(&app, 80, 24);
    assert!(rendered.contains("file-20.rs"));
    assert!(!rendered.contains("author@example.com"));
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Tab)));
    assert_eq!(app.history.detail.focus, HistoryFocus::Diff);
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Tab)));
    assert_eq!(app.history.detail.focus, HistoryFocus::Commit);
    let mut rendered = crate::app::RenderState::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| app.draw_history(frame, frame.area(), &mut rendered, 0, &Palette::for_test()))
        .unwrap();
    assert!(
        Reducer::new(
            &mut app,
            Instant::now(),
            0,
            rendered.take_metrics(crate::app::RenderMetrics::default())
        )
        .handle_history_key(key(KeyCode::PageDown))
    );
    let scroll = app.history.detail.commit_scroll;
    assert!(scroll > 0);
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Esc)));
    assert_eq!(app.history.detail.focus, HistoryFocus::Files);
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Esc)));
    assert!(!app.history.detail.open);
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Char('l'))));
    let assert_position = |app: &App| {
        assert_eq!(
            app.history.detail.tree.selected_file().unwrap().0,
            b"file-20.rs"
        );
        assert_eq!(app.history.detail.commit_scroll, scroll);
    };
    assert_position(&app);
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::BackTab)));
    assert_eq!(app.history.detail.focus, HistoryFocus::Commit);
    for width in [80, 120, 160, 80] {
        render(&app, width, 24);
        assert_position(&app);
    }
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::BackTab)));
    assert_eq!(app.history.detail.focus, HistoryFocus::Diff);
    app.diff.fullscreen = true;
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Esc)));
    assert!(!app.diff.fullscreen);
    assert_eq!(app.history.detail.focus, HistoryFocus::Diff);
}

#[test]
fn history_diff_reuse_preserves_scroll_and_rejects_obsolete_completions() {
    let (_temp, mut app) = app();
    app.history.detail.open = true;
    assert!(reducer(&mut app, 1).request_history_diff());
    let request = app.history.detail.diff_request.clone().unwrap();
    app.complete(Completion::CommitFileDiff {
        origin: DiffOrigin::History,
        revision: request.revision,
        id: request.id.clone(),
        path: request.path.clone(),
        result: Ok(FileDiff::default()),
    });
    assert!(app.diff.file().is_some());
    // Shown again without a highlight, for example after visiting Files, the diff asks again.
    let mut update = reducer(&mut app, 1);
    assert!(update.request_history_diff());
    assert!(matches!(
        update.effects.as_slice(),
        [Effect::Highlight(SyntaxJob {
            target: SyntaxTarget::History { .. },
            ..
        })]
    ));
    let generation = app.refresh.generation;
    assert!(!reducer(&mut app, 0).apply_syntax(crate::app::Highlighted {
        target: SyntaxTarget::History {
            generation,
            revision: 0,
            id: request.id.clone(),
            path: request.path.clone(),
        },
        syntax: vec![Vec::new()],
    }));
    assert!(reducer(&mut app, 0).apply_syntax(crate::app::Highlighted {
        target: SyntaxTarget::History {
            generation,
            revision: request.revision,
            id: request.id.clone(),
            path: request.path.clone(),
        },
        syntax: vec![Vec::new()],
    }));
    let mut update = reducer(&mut app, 1);
    assert!(update.request_history_diff());
    assert!(update.effects.is_empty());
    app.diff.selected = 17;
    app.diff.horizontal = 9;
    assert!(reducer(&mut app, 1).request_history_diff());
    assert_eq!(app.diff.selected, 17);
    assert_eq!(app.diff.horizontal, 9);
    assert!(app.history.detail.diff_request.is_none());
    app.history.detail.tree.select_file(b"file-01.rs");
    assert!(reducer(&mut app, 1).request_history_diff());
    assert!(app.diff.file().is_none());
    assert_eq!(app.diff.selected, 0);
    app.complete(Completion::CommitFileDiff {
        origin: DiffOrigin::History,
        revision: request.revision,
        id: request.id,
        path: request.path,
        result: Ok(FileDiff::default()),
    });
    assert!(app.diff.file().is_none());
    assert_eq!(
        app.history.detail.diff_request.as_ref().unwrap().path,
        "file-01.rs"
    );
    assert!(render(&app, 120, 32).contains("Loading commit diff"));
}

#[test]
fn outdated_history_reply_retires_its_loading_label_after_refresh_failure() {
    let (_temp, mut app) = app();
    app.history.detail.open = true;
    assert!(reducer(&mut app, 1).request_history_diff());
    let request = app.history.detail.diff_request.as_ref().unwrap().clone();
    assert!(render(&app, 120, 32).contains("Loading commit diff"));
    assert!(reducer(&mut app, 1).request_status_refresh());
    let generation = app.refresh.generation;
    assert_ne!(generation, request.generation);
    app.complete(Completion::CommitFileDiff {
        origin: DiffOrigin::History,
        revision: request.revision,
        id: request.id,
        path: request.path,
        result: Ok(FileDiff::default()),
    });
    app.complete(Completion::RefreshFailed {
        generation,
        error: Report::new(RepositoryError::Operation("fixture refresh failure")),
    });
    assert!(app.history.detail.diff_request.is_none());
    assert!(app.diff.file().is_none());
    let screen = render(&app, 120, 32);
    assert!(!screen.contains("Loading commit diff"));
    assert!(screen.contains("Select a file to view its diff"));
}

#[test]
fn reselected_history_file_is_answered_only_by_its_latest_request() {
    let (_temp, mut app) = app();
    app.history.detail.open = true;
    let revision = |app: &App| {
        app.history
            .detail
            .diff_request
            .as_ref()
            .expect("diff request")
            .revision
    };
    // file-00 (A), then file-01 (B), then A again, all in one refresh generation.
    assert!(reducer(&mut app, 1).request_history_diff());
    let first = revision(&app);
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Char('j'))));
    let other = revision(&app);
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Char('k'))));
    let latest = revision(&app);
    let id = app
        .history
        .selected_entry()
        .expect("fixture commit")
        .id
        .clone();
    let reply = |revision, path: &str, result| Completion::CommitFileDiff {
        origin: DiffOrigin::History,
        revision,
        id: id.clone(),
        path: path.into(),
        result,
    };

    app.complete(reply(
        first,
        "file-00.rs",
        Err(Report::new(RepositoryError::Operation(
            "first request failed",
        ))),
    ));
    assert!(app.chrome.message().is_none());
    assert_eq!(revision(&app), latest);
    app.complete(reply(other, "file-01.rs", Ok(FileDiff::default())));
    assert!(app.diff.file().is_none());

    app.complete(reply(latest, "file-00.rs", Ok(FileDiff::default())));
    assert_eq!(
        app.diff.loaded().unwrap().commit(),
        Some((id.as_str(), "file-00.rs"))
    );
    assert!(app.diff.file().is_some());
    assert!(app.history.detail.diff_request.is_none());
    assert!(app.chrome.message().is_none());
}

#[test]
fn history_commit_wrap_exposes_complete_metadata_and_message() {
    let entry = entry();
    let palette = Palette::for_test();
    for width in [20, 46, 78] {
        let layout = CommitLayout::new(&entry, width);
        let lines = layout.visible_lines(0, usize::MAX, &palette);
        assert!(lines.iter().all(|line| line.width() <= width));
        let joined = lines.iter().map(ToString::to_string).collect::<String>();
        assert!(joined.contains(&entry.id));
        assert!(joined.contains(&entry.email));
        assert!(joined.contains("Body line 49"));
    }
}

#[test]
fn history_commit_scroll_reuses_wrap_index_and_projects_only_the_viewport() {
    let (_temp, mut app) = app();
    app.history
        .first_entry_mut()
        .expect("fixture commit")
        .message = "Long commit body with useful context\n".repeat(10_000);
    app.history.detail.open = true;
    app.history.detail.focus = HistoryFocus::Commit;
    let mut rendered = crate::app::RenderState::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    let palette = Palette::for_test();
    terminal
        .draw(|frame| app.draw_history(frame, frame.area(), &mut rendered, 0, &palette))
        .unwrap();
    let pointer = rendered.history_commit_layout().unwrap().rows.as_ptr();
    Reducer::new(
        &mut app,
        Instant::now(),
        0,
        rendered.take_metrics(crate::app::RenderMetrics::default()),
    )
    .handle_history_key(key(KeyCode::PageDown));
    terminal
        .draw(|frame| app.draw_history(frame, frame.area(), &mut rendered, 0, &palette))
        .unwrap();
    let layout = rendered.history_commit_layout().unwrap();
    assert_eq!(layout.rows.as_ptr(), pointer);
    let visible = layout.visible_lines(app.history.detail.commit_scroll, 22, &palette);
    assert_eq!(visible.len(), 22);
    assert!(visible.iter().all(|line| line.width() <= 78));
}

#[test]
fn commit_dates_are_formatted_as_iso_dates() {
    assert_eq!(format_commit_date(1_788_385_711, 0), "2026-09-02");
    assert_eq!(format_commit_date(0, 0), "1970-01-01");
    assert_eq!(format_commit_date(0, -60), "1969-12-31");
}

#[test]
fn commit_source_tracks_diff_side_and_restores_underlying_cursor() {
    use crate::repository::{
        Command, DiffLine, DiffLinePosition, DiffLineType, Hunk,
        files::{CommitSource, Source},
    };
    let (_temp, mut app) = app();
    app.history.detail.open = true;
    app.history.detail.focus = HistoryFocus::Diff;
    assert!(reducer(&mut app, 1).request_history_diff());
    let req = app.history.detail.diff_request.clone().unwrap();
    let lines = [
        (DiffLineType::Add, None, Some(12)),
        (DiffLineType::Delete, Some(4), None),
    ]
    .map(|(line_type, old_lineno, new_lineno)| DiffLine {
        line_type,
        position: DiffLinePosition {
            old_lineno,
            new_lineno,
        },
        ..Default::default()
    });
    app.complete(Completion::CommitFileDiff {
        origin: DiffOrigin::History,
        revision: req.revision,
        id: req.id,
        path: req.path,
        result: Ok(FileDiff {
            hunks: vec![Hunk {
                header_hash: 1,
                lines: lines.into(),
            }],
            lines: 2,
            ..Default::default()
        }),
    });
    app.diff.fullscreen = true;
    app.diff.horizontal = 3;
    let mut previous = 0;
    for (index, parent, row) in [(0, false, 11), (1, true, 3)] {
        app.diff.selected = index;
        let mut r = reducer(&mut app, 1);
        assert!(r.handle_history_key(key(KeyCode::Char('s'))));
        let [
            Effect::Repository(Command::CommitSource {
                revision,
                parent: requested_parent,
                ..
            }),
        ] = r.effects.as_slice()
        else {
            panic!("expected commit source read")
        };
        assert_eq!(*requested_parent, parent);
        let revision = *revision;
        let source = || {
            Ok(CommitSource {
                id: "exact-revision".into(),
                source: Source {
                    text: "line\n".repeat(16),
                    lines: vec!["line".into(); 16],
                    snapshot: 0,
                },
            })
        };
        assert!(!r.complete_commit_source(previous, source()));
        assert!(r.complete_commit_source(revision, source()));
        assert_eq!(app.history.detail.source.as_ref().unwrap().row, row);
        let label = if parent {
            "Parent exact-revision"
        } else {
            "Commit exact-revision"
        };
        assert!(render(&app, 100, 20).contains(label));
        assert!(!reducer(&mut app, 0).apply_commit_source_syntax(previous, vec![]));
        assert!(reducer(&mut app, 0).handle_history_key(key(KeyCode::Down)));
        assert!(reducer(&mut app, 0).handle_history_key(key(KeyCode::Esc)));
        assert_eq!(app.diff.selected, index);
        assert_eq!(app.diff.horizontal, 3);
        assert!(app.diff.fullscreen);
        assert_eq!(app.history.detail.focus, HistoryFocus::Diff);
        assert!(!reducer(&mut app, 0).apply_commit_source_syntax(revision, vec![]));
        previous = revision;
    }
}
