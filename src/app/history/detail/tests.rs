use crate::app::history::HistoryFocus;
use crate::app::history::detail::view::*;
use crate::app::{Effect, SyntaxJob, SyntaxTarget};
use crate::repository::Completion;
use crate::repository::DiffOrigin;
use crate::repository::FileDiff;
use crossterm::event::KeyCode;

use crate::app::history::{
    tests::{app, entry, key, render},
    view::relative_age,
};

#[test]
fn history_details_focus_scroll_and_file_selection_survive_reentry() {
    let (_temp, mut app) = app();
    app.history.tree.select_file(b"file-20.rs");
    assert!(app.handle_history_key(key(KeyCode::Enter)));
    assert_eq!(app.history.focus, HistoryFocus::Files);
    let rendered = render(&app, 80, 24);
    assert!(rendered.contains("file-20.rs"));
    assert!(!rendered.contains("Author:"));
    assert!(app.handle_history_key(key(KeyCode::Tab)));
    assert_eq!(app.history.focus, HistoryFocus::Diff);
    assert!(app.handle_history_key(key(KeyCode::Tab)));
    assert_eq!(app.history.focus, HistoryFocus::Commit);
    let mut rendered = crate::app::RenderState::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| app.draw_history(frame, frame.area(), &mut rendered))
        .unwrap();
    app.context.metrics = rendered.metrics;
    assert!(app.handle_history_key(key(KeyCode::PageDown)));
    let scroll = app.history.commit_scroll;
    assert!(scroll > 0);
    assert!(app.handle_history_key(key(KeyCode::Esc)));
    assert_eq!(app.history.focus, HistoryFocus::Files);
    assert!(app.handle_history_key(key(KeyCode::Esc)));
    assert!(!app.history.detail);
    assert!(app.handle_history_key(key(KeyCode::Char('l'))));
    assert_eq!(app.history.tree.selected_file().unwrap().0, b"file-20.rs");
    assert_eq!(app.history.commit_scroll, scroll);
    assert!(app.handle_history_key(key(KeyCode::BackTab)));
    assert_eq!(app.history.focus, HistoryFocus::Commit);
    for width in [80, 120, 160, 80] {
        render(&app, width, 24);
        assert_eq!(app.history.commit_scroll, scroll);
        assert_eq!(app.history.tree.selected_file().unwrap().0, b"file-20.rs");
    }
    assert!(app.handle_history_key(key(KeyCode::BackTab)));
    assert_eq!(app.history.focus, HistoryFocus::Diff);
    app.diff.fullscreen = true;
    assert!(app.handle_history_key(key(KeyCode::Esc)));
    assert!(!app.diff.fullscreen);
    assert_eq!(app.history.focus, HistoryFocus::Diff);
}

#[test]
fn history_diff_reuse_preserves_scroll_and_rejects_obsolete_completions() {
    let (_temp, mut app) = app();
    app.history.detail = true;
    assert!(app.request_history_diff());
    let request = app.history.diff_request.clone().unwrap();
    app.complete(Completion::CommitFileDiff {
        origin: DiffOrigin::History,
        generation: request.0,
        id: request.1.clone(),
        path: request.2.clone(),
        result: Ok(FileDiff::default()),
    });
    assert!(app.history.diff.is_some());
    // Shown again without a highlight, for example after visiting Files, the diff asks again.
    assert!(app.request_history_diff());
    assert!(matches!(
        app.context.effects.as_slice(),
        [Effect::Highlight(SyntaxJob {
            target: SyntaxTarget::History { .. },
            ..
        })]
    ));
    app.context.effects.clear();
    app.diff.syntax = vec![Vec::new()];
    assert!(app.request_history_diff());
    assert!(app.context.effects.is_empty());
    app.diff.selected = 17;
    app.diff.horizontal = 9;
    assert!(app.request_history_diff());
    assert_eq!(app.diff.selected, 17);
    assert_eq!(app.diff.horizontal, 9);
    assert!(app.history.diff_request.is_none());
    app.history.tree.select_file(b"file-01.rs");
    assert!(app.request_history_diff());
    assert!(app.history.diff.is_none());
    assert!(app.diff.file.is_none());
    assert_eq!(app.diff.selected, 0);
    app.complete(Completion::CommitFileDiff {
        origin: DiffOrigin::History,
        generation: request.0,
        id: request.1,
        path: request.2,
        result: Ok(FileDiff::default()),
    });
    assert!(app.diff.file.is_none());
    assert_eq!(app.history.diff_request.as_ref().unwrap().2, "file-01.rs");
    assert!(render(&app, 120, 32).contains("Loading commit diff"));
}

#[test]
fn history_commit_wrap_exposes_complete_metadata_and_message() {
    let entry = entry();
    for width in [20, 46, 78] {
        let layout = CommitLayout::new(&entry, width);
        let lines = layout.visible_lines(0, usize::MAX);
        assert!(lines.iter().all(|line| line.width() <= width));
        let joined = lines.iter().map(ToString::to_string).collect::<String>();
        assert!(joined.contains(&entry.id));
        assert!(joined.contains(&entry.email));
        assert!(joined.contains("Body line 49"));
    }
    assert_eq!(relative_age(200, 100), "<1m ago");
    assert_eq!(relative_age(0, 3600), "1h ago");
}

#[test]
fn history_commit_scroll_reuses_wrap_index_and_projects_only_the_viewport() {
    let (_temp, mut app) = app();
    app.history.entries[0].message = "Long commit body with useful context\n".repeat(10_000);
    app.history.detail = true;
    app.history.focus = HistoryFocus::Commit;
    let mut rendered = crate::app::RenderState::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| app.draw_history(frame, frame.area(), &mut rendered))
        .unwrap();
    let pointer = rendered
        .history_commit_layout
        .as_ref()
        .unwrap()
        .rows
        .as_ptr();
    app.context.metrics = rendered.metrics;
    app.handle_history_key(key(KeyCode::PageDown));
    terminal
        .draw(|frame| app.draw_history(frame, frame.area(), &mut rendered))
        .unwrap();
    let cached = &rendered.history_commit_layout;
    let layout = cached.as_ref().unwrap();
    assert_eq!(layout.rows.as_ptr(), pointer);
    let visible = layout.visible_lines(app.history.commit_scroll, 22);
    assert_eq!(visible.len(), 22);
    assert!(visible.iter().all(|line| line.width() <= 78));
}

#[test]
fn commit_dates_are_formatted_as_iso_dates() {
    assert_eq!(format_commit_date(1_788_385_711, 0), "2026-09-02");
    assert_eq!(format_commit_date(0, 0), "1970-01-01");
    assert_eq!(format_commit_date(0, -60), "1969-12-31");
}
