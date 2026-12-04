use super::*;
use crate::app::history::PageLoad;
use crate::app::operations::ConfirmAction;
use crate::app::operations::OperationState;
use crate::app::status::Focus;
use crate::app::view::viewport_start;
use crate::config::DEFAULT_CLIPBOARD;
use crate::fixture::stage_and_commit;
use crate::repository::Command;
use crate::repository::Completion;
use crate::repository::DiffKey;
use crate::repository::OperationKind;
use crate::repository::StatusItemType;
use crate::repository::{RevertCommand, RevertEvent, RevertStatus};
use crate::{
    fixture::{git, history_commit, init_repo},
    runtime::{Runtime, input_message},
};
use crossterm::event::Event;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;
use crossterm::event::KeyModifiers;
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

pub(super) struct TestApp {
    state: App,
    pub(in crate::app) runtime: Runtime,
}

/// Settings for a repository path that no worker opens.
pub(in crate::app) fn unopened_settings() -> Settings {
    Settings {
        root: PathBuf::from("not-opened"),
        clipboard: DEFAULT_CLIPBOARD.to_owned(),
        editor: None,
        status_pane_percent: 30,
    }
}

impl TestApp {
    pub(super) fn new(
        root: PathBuf,
        view: View,
        ratio: u16,
        editor: Option<String>,
        clipboard: Option<String>,
    ) -> Self {
        let settings = Settings {
            root: root.clone(),
            clipboard: clipboard.unwrap_or_else(|| DEFAULT_CLIPBOARD.to_owned()),
            editor,
            status_pane_percent: ratio,
        };
        let mut app = Self {
            state: App::new(settings, view, Instant::now()),
            runtime: Runtime::start(root),
        };
        app.dispatch(Message::Start);
        app
    }

    fn dispatch(&mut self, message: Message) -> bool {
        self.runtime.dispatch(&mut self.state, message).unwrap()
    }

    pub(super) fn handle(&mut self, event: Event) -> bool {
        input_message(event).is_some_and(|message| self.dispatch(message))
    }

    pub(super) fn complete(&mut self, completion: Completion) {
        self.dispatch(Message::Repository(RepositoryMessage::Completed(
            completion,
        )));
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent) -> bool {
        let changed = self.state.handle_key(key);
        self.flush();
        changed
    }

    fn handle_history_diff_key(&mut self, key: KeyEvent) -> bool {
        let changed = self.state.handle_history_diff_key(key);
        self.flush();
        changed
    }

    fn request_history(&mut self) {
        self.state.request_history();
        self.flush();
    }

    pub(super) fn copy_review(&mut self) {
        self.state.copy_review();
        self.flush();
        self.complete_clipboard();
    }

    pub(super) fn complete_clipboard(&mut self) {
        self.flush();
        assert!(
            self.runtime
                .receive_clipboard(&mut self.state, Duration::from_secs(2))
                .unwrap()
        );
    }

    fn flush(&mut self) {
        let effects = self.state.take_effects();
        self.runtime.run_effects(&mut self.state, effects).unwrap();
        self.state.context.repository_slots = self.runtime.available_repository_slots();
    }
}

impl Deref for TestApp {
    type Target = App;
    fn deref(&self) -> &App {
        &self.state
    }
}

impl DerefMut for TestApp {
    fn deref_mut(&mut self) -> &mut App {
        &mut self.state
    }
}

#[test]
fn refresh_emits_effects_without_opening_the_repository() {
    let now = Instant::now();
    let metrics = RenderMetrics::default();
    let mut state = App::new(unopened_settings(), View::Files, now);
    let startup = state.update(Message::Start, now, 1, metrics);
    assert!(startup.changed);
    assert!(
        matches!(startup.effects.as_slice(), [Effect::Files(request), Effect::Repository(Command::Refresh { generation: 1 })] if request.revision == 1)
    );
    assert!(state.refresh.status_in_flight);
    let idle = state.update(Message::Tick, now, 1, metrics);
    assert!(!idle.changed);
    assert!(idle.effects.is_empty());
}

#[test]
fn obsolete_status_failure_does_not_retire_the_current_refresh() {
    let now = Instant::now();
    let metrics = RenderMetrics::default();
    let mut state = App::new(unopened_settings(), View::Status, now);
    state.update(Message::Start, now, 1, metrics);
    let message = |generation| {
        Message::Repository(RepositoryMessage::Completed(Completion::RefreshFailed {
            generation,
            error: rootcause::Report::new(crate::repository::RepositoryError::Operation(
                "fixture error",
            )),
        }))
    };
    let obsolete = state.update(message(0), now, 1, metrics);
    assert!(!obsolete.changed);
    assert!(obsolete.effects.is_empty());
    assert!(state.refresh.status_in_flight);
    assert!(state.chrome.message.is_none());
    let current = state.update(message(1), now, 1, metrics);
    assert!(current.changed);
    assert!(!state.refresh.status_in_flight);
    assert_eq!(state.chrome.message.as_deref(), Some("fixture error"));
}

#[test]
fn refused_reload_keeps_the_accepted_refresh_current() {
    let now = Instant::now();
    let metrics = RenderMetrics::default();
    let reload = || {
        Message::Input(Input::Key(KeyEvent::new(
            KeyCode::Char('R'),
            KeyModifiers::NONE,
        )))
    };
    for succeeds in [true, false] {
        let mut state = App::new(unopened_settings(), View::Status, now);
        state.update(Message::Start, now, 1, metrics);
        assert_eq!(state.refresh.generation, 1);
        let shown = DiffKey {
            path: "shown.txt".into(),
            staged: false,
        };
        state.diff.key = Some(shown.clone());
        state.history.page = PageLoad::Loading;

        let refused = state.update(reload(), now, 0, metrics);
        assert!(refused.effects.is_empty());
        assert_eq!(
            state.chrome.message.as_deref(),
            Some("repository operation queue is full")
        );
        assert_eq!(state.refresh.generation, 1);
        assert!(state.history.page == PageLoad::Loading);
        assert_eq!(state.diff.key.as_ref(), Some(&shown));

        let reply = if succeeds {
            Completion::Status {
                generation: 1,
                unstaged: Vec::new(),
                staged: Vec::new(),
                renames: Vec::new(),
                revert: RevertStatus::None,
            }
        } else {
            Completion::RefreshFailed {
                generation: 1,
                error: rootcause::Report::new(crate::repository::RepositoryError::Operation(
                    "fixture error",
                )),
            }
        };
        let completed = Message::Repository(RepositoryMessage::Completed(reply));
        assert!(state.update(completed, now, 1, metrics).changed);
        assert!(!state.refresh.status_in_flight);

        let changed = Message::Repository(RepositoryMessage::Changed(RefreshScope::Status));
        let watched = state.update(changed, now, 1, metrics);
        assert!(matches!(
            watched.effects.as_slice(),
            [Effect::Repository(Command::Refresh { generation: 2 })]
        ));
        assert!(state.refresh.status_in_flight);
    }
}

#[test]
fn empty_status_renders_without_workers() {
    let app = App::new(unopened_settings(), View::Status, Instant::now());
    let mut rendered = RenderState::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 12)).unwrap();
    terminal
        .draw(|frame| app.draw(frame, &mut rendered))
        .unwrap();
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert!(text.contains("Status [1]"));
    assert!(text.contains("Unstaged · 0"));
    assert!(text.contains("Staged · 0"));
    assert!(rendered.metrics.staged_height.is_some());
    assert!(app.context.metrics.staged_height.is_none());
}

pub(super) fn history_app(count: usize) -> (tempfile::TempDir, TestApp) {
    let temp = tempfile::tempdir().expect("temporary repository");
    let path = temp.path();
    init_repo(path);
    if count > 0 {
        let tree = git(path, &["mktree"]);
        let mut parent = None;
        for index in 0..count {
            parent = Some(history_commit(
                path,
                tree.trim(),
                i64::try_from(index).unwrap(),
                parent.as_deref().as_slice(),
            ));
        }
        git(path, &["update-ref", "refs/heads/main", &parent.unwrap()]);
    }
    let mut app = TestApp::new(temp.path().to_path_buf(), View::Status, 30, None, None);
    app.request_history();
    (temp, app)
}

fn complete_history_page(app: &mut TestApp) {
    loop {
        let completion = app
            .runtime
            .repository
            .completions
            .recv_timeout(Duration::from_secs(10))
            .expect("history completion");
        if matches!(completion, Completion::History { .. }) {
            assert!(matches!(
                &completion,
                Completion::History { page: Ok(_), .. }
            ));
            app.complete(completion);
            return;
        }
    }
}

#[test]
fn history_appends_pages_rejects_stale_results_and_stops_at_exhaustion() {
    let (_temp, mut app) = history_app(201);
    complete_history_page(&mut app);
    assert_eq!(app.history.entries.len(), 200);
    let first = app.history.entries[0].id.clone();
    let graph = app.history.graph.clone();
    app.history.selected = 120;
    let selected = app.history.entries[120].id.clone();
    let cursor = app.history.cursor;
    assert!(cursor.is_some());
    app.request_history();
    for (generation, cursor) in [
        (app.refresh.generation - 1, cursor),
        (app.refresh.generation, None),
    ] {
        app.complete(Completion::History {
            generation,
            cursor,
            page: Ok(crate::repository::HistoryPage {
                entries: Vec::new(),
                next: None,
            }),
        });
        assert!(app.history.page == PageLoad::Loading);
        assert_eq!(app.history.entries.len(), 200);
    }
    complete_history_page(&mut app);
    assert_eq!(app.history.entries.len(), 201);
    assert_eq!(app.history.entries[0].id, first);
    assert_eq!(app.history.entries[app.history.selected].id, selected);
    assert_eq!(&app.history.graph[..200], graph.as_slice());
    assert!(app.history.page == PageLoad::Exhausted);
    app.history.matches = vec!["missing search result".into()];
    app.select_history_match();
    app.request_history();
    assert!(app.history.page != PageLoad::Loading);
}

#[test]
fn history_refresh_restores_selection_beyond_the_first_page() {
    let (_temp, mut app) = history_app(201);
    complete_history_page(&mut app);
    app.request_history();
    complete_history_page(&mut app);
    app.history.selected = 200;
    let selected = app.history.entries[200].id.clone();
    let generation = app.refresh.generation;
    assert!(app.request_status_refresh());
    app.request_history();
    app.complete(Completion::History {
        generation,
        cursor: None,
        page: Ok(crate::repository::HistoryPage {
            entries: Vec::new(),
            next: None,
        }),
    });
    assert!(app.history.page == PageLoad::Loading);
    complete_history_page(&mut app);
    assert_eq!(app.history.entries.len(), 200);
    assert!(app.history.page == PageLoad::Loading);
    complete_history_page(&mut app);
    assert_eq!(app.history.selected, 200);
    assert_eq!(app.history.entries[app.history.selected].id, selected);
    assert!(app.history.restore.is_none());
}

#[test]
fn history_search_loads_pages_until_the_target_is_found() {
    let (_temp, mut app) = history_app(201);
    complete_history_page(&mut app);
    let target = git(&app.settings.root, &["rev-list", "--max-parents=0", "HEAD"])
        .trim()
        .to_owned();
    app.history.query = "commit 0".into();
    app.history.matches = vec![target.clone()];
    app.select_history_match();
    app.flush();
    assert!(app.history.page == PageLoad::Loading);
    complete_history_page(&mut app);
    assert_eq!(app.history.entries[app.history.selected].id, target);
    assert!(app.history.page != PageLoad::Loading);
}

#[test]
fn open_missing_worktree_file_does_not_toggle_fullscreen_or_create_file() {
    let (temp, mut app) = history_app(0);
    app.settings.editor = Some("true".into());
    app.view = View::History;
    app.diff.key = Some(DiffKey {
        path: "commit:deleted.rs".into(),
        staged: false,
    });
    app.history.diff = Some(("commit".into(), "deleted.rs".into()));
    assert!(app.handle_history_diff_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE)));
    assert!(!app.diff.fullscreen);
    assert!(!temp.path().join("deleted.rs").exists());
    assert_eq!(
        app.chrome.message.as_deref(),
        Some("working-tree file is unavailable: deleted.rs")
    );
}

#[test]
fn status_diff_l_opens_fullscreen_and_escape_returns_to_tree() {
    let (_temp, mut app) = history_app(0);
    app.status.focus = Focus::Diff;
    assert!(app.handle(Event::Key(KeyEvent::new(
        KeyCode::Char('l'),
        KeyModifiers::NONE
    ))));
    assert!(app.diff.fullscreen);
    assert!(app.handle(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))));
    assert!(!app.diff.fullscreen);
    assert_eq!(app.status.focus, Focus::Unstaged);
}

#[test]
fn viewport_projection_stays_bounded() {
    assert_eq!(viewport_start(500, 1_000, 20), 490);
    assert_eq!(viewport_start(999, 1_000, 20), 980);
}

#[test]
fn release_events_do_not_dispatch_messages() {
    let event = Event::Key(KeyEvent::new_with_kind(
        KeyCode::Char('2'),
        KeyModifiers::NONE,
        KeyEventKind::Release,
    ));
    assert!(input_message(event).is_none());
}

#[test]
fn stale_status_is_ignored_and_current_status_preserves_path_selection() {
    let temp = tempfile::tempdir().expect("temporary repository");
    init_repo(temp.path());
    let mut app = TestApp::new(temp.path().to_path_buf(), View::Status, 30, None, None);
    app.refresh.generation = 5;
    app.complete(Completion::Status {
        generation: 5,
        unstaged: vec![status("alpha"), status("beta")],
        staged: Vec::new(),
        renames: Vec::new(),
        revert: crate::repository::RevertStatus::None,
    });
    app.status.unstaged_tree.select_file(b"beta");

    app.complete(Completion::Status {
        generation: 4,
        unstaged: vec![status("stale")],
        staged: Vec::new(),
        renames: Vec::new(),
        revert: crate::repository::RevertStatus::None,
    });
    assert_eq!(
        app.state
            .status
            .unstaged_tree
            .selected_file()
            .expect("selected file")
            .0,
        b"beta"
    );

    app.complete(Completion::Status {
        generation: 5,
        unstaged: vec![status("gamma"), status("beta")],
        staged: Vec::new(),
        renames: Vec::new(),
        revert: crate::repository::RevertStatus::None,
    });
    assert_eq!(
        app.state
            .status
            .unstaged_tree
            .selected_file()
            .expect("selected file")
            .0,
        b"beta"
    );
}

fn finish_revert_status_refresh(app: &mut TestApp) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.refresh.status_in_flight {
        let completion = app
            .runtime
            .repository
            .completions
            .recv_deadline(deadline)
            .expect("status refresh");
        if let Completion::RefreshFailed { error, .. } = &completion {
            panic!("status refresh failed: {error:?}");
        }
        app.complete(completion);
    }
}

fn receive_revert_event(app: &mut TestApp) -> RevertEvent {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let completion = app
            .runtime
            .repository
            .completions
            .recv_deadline(deadline)
            .expect("revert completion");
        if let Completion::Revert(event) = completion {
            return event;
        }
        app.complete(completion);
    }
}

fn conflicted_revert_app() -> (tempfile::TempDir, TestApp, String) {
    let temp = tempfile::tempdir().expect("temporary repository");
    let path = temp.path();
    init_repo(path);
    git(path, &["config", "--local", "core.hooksPath", ".git/hooks"]);
    for content in ["before\n", "after\n", "conflict\n"] {
        std::fs::write(path.join("file.txt"), content).expect("write fixture file");
        stage_and_commit(path, "file.txt", content.trim());
    }
    let head = git(path, &["rev-parse", "--verify", "HEAD"])
        .trim()
        .to_owned();
    let source = git(path, &["rev-parse", "--verify", "HEAD^"])
        .trim()
        .to_owned();
    let mut app = TestApp::new(path.to_path_buf(), View::Status, 30, None, None);
    finish_revert_status_refresh(&mut app);
    assert!(app.request_revert(RevertCommand::PreviewPrepare { source }));
    app.flush();
    let RevertEvent::Preview(result) = receive_revert_event(&mut app) else {
        panic!("expected a prepare preview");
    };
    app.complete(Completion::Revert(RevertEvent::Preview(Ok(
        result.expect("preview revert")
    ))));
    assert!(app.operations.confirmation.is_some());
    assert!(app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)));
    let RevertEvent::Finished(result) = receive_revert_event(&mut app) else {
        panic!("expected revert result");
    };
    let status = result.expect("start conflicted revert");
    assert!(matches!(status, RevertStatus::Owned(_)));
    app.complete(Completion::Revert(RevertEvent::Finished(Ok(status))));
    finish_revert_status_refresh(&mut app);
    assert!(app.operations.commit_editor.is_none());
    assert!(!app.operations.changing());
    (temp, app, head)
}

fn preview_revert_abort(app: &mut TestApp) {
    assert!(app.handle_key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::NONE)));
    let RevertEvent::Preview(result) = receive_revert_event(app) else {
        panic!("expected an abort preview");
    };
    app.complete(Completion::Revert(RevertEvent::Preview(Ok(
        result.expect("preview abort")
    ))));
    let confirmation = app
        .operations
        .confirmation
        .as_ref()
        .expect("abort confirmation");
    assert!(matches!(
        confirmation.action,
        ConfirmAction::ApproveRevert(_)
    ));
    assert_eq!(confirmation.title, "Abort revert");
    assert!(!app.operations.changing());
}

#[test]
fn revert_abort_cancellation_preserves_conflict_and_edits() {
    for cancel in [KeyCode::Esc, KeyCode::Char('n')] {
        let (temp, mut app, head) = conflicted_revert_app();
        let path = temp.path();
        let before = git(path, &["ls-files", "--unmerged"]);
        assert_ne!(before, "");
        std::fs::write(path.join("file.txt"), "additional edit\n").expect("edit revert path");
        preview_revert_abort(&mut app);
        assert!(app.handle_key(KeyEvent::new(cancel, KeyModifiers::NONE)));
        assert!(app.operations.confirmation.is_none());
        assert!(!app.operations.revert_request);
        assert_eq!(git(path, &["rev-parse", "HEAD"]).trim(), head);
        assert_eq!(git(path, &["ls-files", "--unmerged"]), before);
        assert_eq!(
            std::fs::read(path.join("file.txt")).unwrap(),
            b"additional edit\n"
        );
    }
}

#[test]
fn revert_confirmed_abort_restores_head_and_clears_state() {
    let (temp, mut app, head) = conflicted_revert_app();
    let path = temp.path();
    preview_revert_abort(&mut app);
    assert!(app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)));
    let RevertEvent::Aborted(result) = receive_revert_event(&mut app) else {
        panic!("expected an abort completion");
    };
    result.expect("abort revert");
    app.complete(Completion::Revert(RevertEvent::Aborted(Ok(()))));
    finish_revert_status_refresh(&mut app);
    assert!(!app.operations.changing());
    assert!(app.operations.revert == RevertStatus::None);
    assert_eq!(git(path, &["rev-parse", "HEAD"]).trim(), head);
    assert_eq!(git(path, &["status", "--porcelain"]), "");
    assert_eq!(std::fs::read(path.join("file.txt")).unwrap(), b"conflict\n");
    assert!(!path.join(".git/REVERT_HEAD").exists());
}

#[test]
fn revert_cannot_abort_while_mutation_or_operation_is_active() {
    let (_temp, mut app, _) = conflicted_revert_app();
    let abort = KeyEvent::new(KeyCode::Char('A'), KeyModifiers::NONE);
    app.operations.queued_writes = 1;
    assert!(!app.handle_key(abort));
    assert!(!app.operations.revert_request);
    app.operations.queued_writes = 0;
    app.operations.current = Some(OperationState {
        kind: OperationKind::Commit,
        started: Instant::now(),
        output: Vec::new(),
        drawer_open: false,
        scroll: 0,
        active: true,
        ansi_escape: false,
    });
    assert!(!app.handle_key(abort));
    assert!(app.operations.confirmation.is_none());
    app.operations.current = None;
    preview_revert_abort(&mut app);
    app.operations.queued_writes = 1;
    assert!(app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)));
    assert!(app.operations.confirmation.is_some());
    assert!(!app.operations.revert_request);
}

fn status(path: &str) -> crate::repository::StatusItem {
    crate::repository::StatusItem {
        path: path.into(),
        status: StatusItemType::Modified,
    }
}
