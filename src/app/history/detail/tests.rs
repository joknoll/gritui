use super::DiffRequest;
use crate::app::history::HistoryFocus;
use crate::app::history::tests::{app, entry, render};
use crate::app::style::Palette;
use crate::app::tests::{completed, key, reducer, send};
use crate::app::ui::history::commit::*;
use crate::app::update::Reducer;
use crate::app::{App, Effect, Highlighted, Message, RenderMetrics, SyntaxJob, SyntaxTarget};
use crate::repository::{Completion, DiffOrigin, FileDiff, RepositoryError, RepositoryResult};
use crossterm::event::KeyCode;
use rootcause::Report;
use std::time::Instant;

fn diff_reply(request: &DiffRequest, result: RepositoryResult<FileDiff>) -> Message {
    completed(Completion::CommitFileDiff {
        origin: DiffOrigin::History,
        revision: request.revision,
        id: request.id.clone(),
        path: request.path.clone(),
        result,
    })
}

/// Open the details of `app()` with the diff of its first file loaded.
fn loaded_diff() -> (App, DiffRequest) {
    let mut app = app();
    app.history.detail.open = true;
    assert!(reducer(&mut app, 1).request_history_diff());
    let request = app.history.detail.diff_request.clone().unwrap();
    send(&mut app, diff_reply(&request, Ok(FileDiff::default())));
    assert!(app.diff.file().is_some());
    (app, request)
}

#[test]
fn history_detail_esc_steps_back_one_level() {
    let mut app = app();
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Enter)));
    assert_eq!(app.history.detail.focus, HistoryFocus::Files);
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Tab)));
    assert_eq!(app.history.detail.focus, HistoryFocus::Diff);
    app.diff.fullscreen = true;
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Esc)));
    assert!(!app.diff.fullscreen);
    assert_eq!(app.history.detail.focus, HistoryFocus::Diff);
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Tab)));
    assert_eq!(app.history.detail.focus, HistoryFocus::Commit);
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Esc)));
    assert_eq!(app.history.detail.focus, HistoryFocus::Files);
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Esc)));
    assert!(!app.history.detail.open);
}

#[test]
fn history_detail_reentry_keeps_the_file_and_commit_scroll() {
    let mut app = app();
    app.history.detail.tree.select_file(b"file-20.rs");
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Enter)));
    app.history.detail.focus = HistoryFocus::Commit;
    let mut rendered = crate::app::RenderState::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| app.draw_history(frame, frame.area(), &mut rendered, 0, &Palette::for_test()))
        .unwrap();
    let metrics = rendered.take_metrics(RenderMetrics::default());
    assert!(
        Reducer::new(&mut app, Instant::now(), 0, metrics)
            .handle_history_key(key(KeyCode::PageDown))
    );
    let scroll = app.history.detail.commit_scroll;
    assert!(scroll > 0);
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Esc)));
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Esc)));
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Char('l'))));
    for width in [80, 120, 160, 80] {
        render(&app, width, 24);
        assert_eq!(
            app.history.detail.tree.selected_file().unwrap().0,
            b"file-20.rs"
        );
        assert_eq!(app.history.detail.commit_scroll, scroll);
    }
}

#[test]
fn reshown_history_diff_keeps_its_scroll() {
    let (mut app, request) = loaded_diff();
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
    assert!(reducer(&mut app, 0).apply_syntax(Highlighted {
        target: SyntaxTarget::History {
            generation,
            revision: request.revision,
            id: request.id,
            path: request.path,
        },
        syntax: vec![Vec::new()],
    }));
    app.diff.selected = 17;
    app.diff.horizontal = 9;
    let mut update = reducer(&mut app, 1);
    assert!(update.request_history_diff());
    assert!(update.effects.is_empty());
    assert_eq!((app.diff.selected, app.diff.horizontal), (17, 9));
    assert!(app.history.detail.diff_request.is_none());
}

#[test]
fn switching_history_file_ignores_the_old_reply() {
    let (mut app, request) = loaded_diff();
    app.diff.selected = 17;
    app.history.detail.tree.select_file(b"file-01.rs");
    assert!(reducer(&mut app, 1).request_history_diff());
    assert!(app.diff.file().is_none());
    assert_eq!(app.diff.selected, 0);
    send(&mut app, diff_reply(&request, Ok(FileDiff::default())));
    assert!(app.diff.file().is_none());
    assert_eq!(
        app.history.detail.diff_request.as_ref().unwrap().path,
        "file-01.rs"
    );
    assert!(render(&app, 120, 32).contains("Loading commit diff"));
}

#[test]
fn outdated_history_reply_retires_its_loading_label_after_refresh_failure() {
    let mut app = app();
    app.history.detail.open = true;
    assert!(reducer(&mut app, 1).request_history_diff());
    let request = app.history.detail.diff_request.clone().unwrap();
    assert!(render(&app, 120, 32).contains("Loading commit diff"));
    assert!(reducer(&mut app, 1).request_status_refresh());
    let generation = app.refresh.generation;
    assert_ne!(generation, request.generation);
    send(&mut app, diff_reply(&request, Ok(FileDiff::default())));
    send(
        &mut app,
        completed(Completion::RefreshFailed {
            generation,
            error: Report::new(RepositoryError::Operation("fixture refresh failure")),
        }),
    );
    assert!(app.history.detail.diff_request.is_none());
    assert!(app.diff.file().is_none());
    let screen = render(&app, 120, 32);
    assert!(!screen.contains("Loading commit diff"));
    assert!(screen.contains("Select a file to view its diff"));
}

#[test]
fn reselected_history_file_is_answered_only_by_its_latest_request() {
    let mut app = app();
    app.history.detail.open = true;
    let request = |app: &App| {
        app.history
            .detail
            .diff_request
            .clone()
            .expect("diff request")
    };
    // file-00 (A), then file-01 (B), then A again, all in one refresh generation.
    assert!(reducer(&mut app, 1).request_history_diff());
    let first = request(&app);
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Char('j'))));
    let other = request(&app);
    assert!(reducer(&mut app, 1).handle_history_key(key(KeyCode::Char('k'))));
    let latest = request(&app);

    let failure = Err(Report::new(RepositoryError::Operation(
        "first request failed",
    )));
    send(&mut app, diff_reply(&first, failure));
    assert!(app.chrome.message().is_none());
    assert_eq!(request(&app).revision, latest.revision);
    send(&mut app, diff_reply(&other, Ok(FileDiff::default())));
    assert!(app.diff.file().is_none());

    send(&mut app, diff_reply(&latest, Ok(FileDiff::default())));
    assert_eq!(
        app.diff.loaded().unwrap().commit(),
        Some((latest.id.as_str(), "file-00.rs"))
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
    let mut app = app();
    app.history.detail.open = true;
    app.history.detail.focus = HistoryFocus::Diff;
    assert!(reducer(&mut app, 1).request_history_diff());
    let request = app.history.detail.diff_request.clone().unwrap();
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
    let diff = FileDiff {
        hunks: vec![Hunk {
            header_hash: 1,
            lines: lines.into(),
        }],
        lines: 2,
        ..Default::default()
    };
    send(&mut app, diff_reply(&request, Ok(diff)));
    app.diff.fullscreen = true;
    app.diff.horizontal = 3;
    for (index, parent, row) in [(0, false, 11), (1, true, 3)] {
        app.diff.selected = index;
        let mut update = reducer(&mut app, 1);
        assert!(update.handle_history_key(key(KeyCode::Char('s'))));
        let [
            Effect::Repository(Command::CommitSource {
                revision,
                parent: requested_parent,
                ..
            }),
        ] = update.effects.as_slice()
        else {
            panic!("expected commit source read")
        };
        assert_eq!(*requested_parent, parent);
        let revision = *revision;
        let source = CommitSource {
            id: "exact-revision".into(),
            source: Source {
                text: "line\n".repeat(16),
                lines: vec!["line".into(); 16],
                snapshot: 0,
            },
        };
        assert!(update.complete_commit_source(revision, Ok(source)));
        assert_eq!(app.history.detail.source.as_ref().unwrap().row, row);
        let label = if parent {
            "Parent exact-revision"
        } else {
            "Commit exact-revision"
        };
        assert!(render(&app, 100, 20).contains(label));
        assert!(reducer(&mut app, 0).handle_history_key(key(KeyCode::Down)));
        assert!(reducer(&mut app, 0).handle_history_key(key(KeyCode::Esc)));
        assert_eq!(app.diff.selected, index);
        assert_eq!(app.diff.horizontal, 3);
        assert!(app.diff.fullscreen);
        assert_eq!(app.history.detail.focus, HistoryFocus::Diff);
    }
}
