mod headless;

use super::diff::{DiffPreview, DiffTarget};
use super::*;
use crate::app::history::PageLoad;
use crate::app::status::Focus;
use crate::app::update::Reducer;
use crate::config::DEFAULT_CLIPBOARD;
use crate::fixture::stage_and_commit;
use crate::repository::Completion;
use crate::repository::DiffKey;
use crate::repository::StatusItemType;
use crate::repository::{DiffLine, DiffLinePosition, DiffLineType, FileDiff, Hunk, StatusItem};
use crate::repository::{REVERT_IN_PROGRESS, RevertCommand, RevertStatus};
use crate::{
    fixture::{git, history_commit, init_repo},
    runtime::{Runtime, input_message},
};
use crossterm::event::Event;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;
use crossterm::event::KeyModifiers;
use ratatui::buffer::{Buffer, Cell};
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

/// How long a test waits for worker replies before it fails.
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) struct TestApp {
    state: App,
    pub(in crate::app) runtime: Runtime,
}

/// Start a reducer for focused handler tests that inspect or discard their own effects.
pub(super) fn reducer(app: &mut App, repository_slots: usize) -> Reducer<'_> {
    Reducer::new(
        app,
        Instant::now(),
        repository_slots,
        RenderMetrics::default(),
    )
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

pub(in crate::app) fn loaded_status_diff(path: &str, file: FileDiff) -> DiffPreview {
    DiffPreview::loaded(
        DiffTarget::Status {
            request: crate::repository::StatusDiffRequest {
                generation: 0,
                revision: 0,
                key: DiffKey {
                    path: path.into(),
                    staged: false,
                },
            },
            stage_snapshot: None,
            discard_approval: None,
        },
        file,
    )
}

/// An unmodified key press.
pub(in crate::app) const fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// A character typed with Shift held.
pub(in crate::app) const fn shifted(character: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(character), KeyModifiers::SHIFT)
}

/// The message a key press delivers.
pub(in crate::app) const fn input(key: KeyEvent) -> Message {
    Message::Input(Input::Key(key))
}

/// The message a repository worker reply delivers.
pub(in crate::app) const fn completed(completion: Completion) -> Message {
    Message::Repository(RepositoryMessage::Completed(completion))
}

/// Apply one message now with free repository slots, returning its effects.
pub(in crate::app) fn send(app: &mut App, message: Message) -> Vec<Effect> {
    app.update(message, Instant::now(), 8, RenderMetrics::default())
        .effects
}

/// Press one unmodified key, returning its effects.
pub(in crate::app) fn press(app: &mut App, code: KeyCode) -> Vec<Effect> {
    send(app, input(key(code)))
}

/// A modified path, as Status lists it.
pub(in crate::app) fn modified(path: &str) -> StatusItem {
    StatusItem {
        path: path.into(),
        status: StatusItemType::Modified,
    }
}

/// A Status refresh reply on `main` with no revert in progress.
pub(in crate::app) fn status_reply(
    generation: u64,
    unstaged: Vec<StatusItem>,
    staged: Vec<StatusItem>,
) -> Completion {
    Completion::Status {
        head: "main".into(),
        tracking: String::new(),
        generation,
        unstaged,
        staged,
        revert: RevertStatus::None,
    }
}

/// A diff made of one hunk holding `lines`.
pub(in crate::app) fn one_hunk(lines: Vec<DiffLine>) -> FileDiff {
    FileDiff {
        lines: lines.len(),
        hunks: vec![Hunk {
            header_hash: 42,
            lines,
        }],
        ..FileDiff::default()
    }
}

/// A hunk header line.
pub(in crate::app) fn header_line(content: &str) -> DiffLine {
    DiffLine {
        line_type: DiffLineType::Header,
        content: content.into(),
        ..DiffLine::default()
    }
}

/// A line added as new line `number`.
pub(in crate::app) fn added_line(number: u32, content: &str) -> DiffLine {
    DiffLine {
        line_type: DiffLineType::Add,
        content: content.into(),
        position: DiffLinePosition {
            old_lineno: None,
            new_lineno: Some(number),
        },
    }
}

/// A line deleted from old line `number`.
pub(in crate::app) fn deleted_line(number: u32, content: &str) -> DiffLine {
    DiffLine {
        line_type: DiffLineType::Delete,
        content: content.into(),
        position: DiffLinePosition {
            old_lineno: Some(number),
            new_lineno: None,
        },
    }
}

/// Every cell symbol of a drawn buffer, row after row.
pub(in crate::app) fn buffer_text(buffer: &Buffer) -> String {
    buffer.content().iter().map(Cell::symbol).collect()
}

/// Each row of a drawn buffer, without trailing blanks.
pub(in crate::app) fn buffer_rows(buffer: &Buffer) -> Vec<String> {
    let width = usize::from(buffer.area.width);
    assert!(width > 0, "the test screen has at least one column");
    buffer
        .content()
        .chunks_exact(width)
        .map(|row| {
            row.iter()
                .map(Cell::symbol)
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

impl TestApp {
    /// Open `root` with default settings and start its workers.
    pub(super) fn new(root: PathBuf, view: View) -> Self {
        let target = crate::repository::SessionTarget::discover(&root).expect("discover fixture");
        let settings = Settings {
            root,
            ..unopened_settings()
        };
        let mut app = Self {
            state: App::new(settings, view, Instant::now()),
            runtime: Runtime::start(target),
        };
        app.dispatch(Message::Start);
        app
    }

    /// Press one unmodified key as terminal input.
    pub(in crate::app) fn press(&mut self, code: KeyCode) -> bool {
        self.handle(Event::Key(key(code)))
    }

    /// Type each character of `text` as terminal input.
    pub(in crate::app) fn type_text(&mut self, text: &str) {
        for character in text.chars() {
            self.press(KeyCode::Char(character));
        }
    }

    /// Wait for the next worker reply without applying it.
    fn next_reply(&self) -> Completion {
        self.reply_by(reply_deadline())
    }

    /// Apply worker replies until `done` holds.
    pub(in crate::app) fn pump_until(&mut self, done: impl Fn(&App) -> bool) {
        let deadline = reply_deadline();
        while !done(&self.state) {
            let completion = self.reply_by(deadline);
            self.complete(completion);
        }
    }

    /// Apply worker replies until one is `wanted`, and return that one unapplied.
    pub(in crate::app) fn pump_until_reply(
        &mut self,
        wanted: impl Fn(&Completion) -> bool,
    ) -> Completion {
        let deadline = reply_deadline();
        loop {
            let completion = self.reply_by(deadline);
            if wanted(&completion) {
                return completion;
            }
            self.complete(completion);
        }
    }

    fn reply_by(&self, deadline: Instant) -> Completion {
        self.runtime
            .repository
            .completions
            .recv_deadline(deadline)
            .expect("repository reply")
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
        self.reduce(|reducer| reducer.handle_key(key))
    }

    fn request_history(&mut self) {
        self.reduce(Reducer::request_history);
    }

    pub(super) fn copy_review(&mut self) {
        self.reduce(Reducer::copy_review);
        self.complete_clipboard();
    }

    pub(super) fn complete_clipboard(&mut self) {
        assert!(
            self.runtime
                .receive_clipboard(&mut self.state, Duration::from_secs(2))
                .unwrap()
        );
    }

    /// Exercise a private handler, then run only the effects from that invocation.
    pub(super) fn reduce<'state, T>(
        &'state mut self,
        handle: impl FnOnce(&mut Reducer<'state>) -> T,
    ) -> T {
        let mut reducer = reducer(&mut self.state, self.runtime.available_repository_slots());
        let result = handle(&mut reducer);
        let Reducer { app, effects, .. } = reducer;
        self.runtime.run_effects(app, effects).unwrap();
        result
    }
}

fn reply_deadline() -> Instant {
    Instant::now()
        .checked_add(REPLY_TIMEOUT)
        .expect("repository reply deadline")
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
    let mut app = TestApp::new(temp.path().to_path_buf(), View::Status);
    app.request_history();
    (temp, app)
}

fn complete_history_page(app: &mut TestApp) {
    loop {
        let completion = app.next_reply();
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
fn history_appends_the_next_page() {
    let (_temp, mut app) = history_app(201);
    complete_history_page(&mut app);
    assert_eq!(app.history.rows().len(), 200);
    let first = app
        .history
        .rows()
        .first()
        .expect("first entry")
        .entry
        .id
        .clone();
    app.history.selected = 120;
    let selected = app
        .history
        .rows()
        .get(120)
        .expect("entry 120")
        .entry
        .id
        .clone();

    app.request_history();
    complete_history_page(&mut app);
    assert_eq!(app.history.rows().len(), 201);
    assert_eq!(
        app.history.rows().first().map(|row| row.entry.id.as_str()),
        Some(first.as_str())
    );
    assert_eq!(
        app.history.selected_entry().map(|entry| entry.id.as_str()),
        Some(selected.as_str())
    );
}

#[test]
fn exhausted_history_requests_no_more_pages() {
    let (_temp, mut app) = history_app(2);
    complete_history_page(&mut app);
    assert!(app.history.page == PageLoad::Exhausted);
    app.request_history();
    assert!(app.history.page == PageLoad::Exhausted);
}

#[test]
fn stale_history_pages_are_ignored() {
    let (_temp, mut app) = history_app(201);
    complete_history_page(&mut app);
    let cursor = app.history.cursor;
    assert!(cursor.is_some());
    app.request_history();
    // One is from an older refresh, the other answers a reload of the first page.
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
        assert_eq!(app.history.rows().len(), 200);
    }
}

#[test]
fn history_refresh_restores_selection_beyond_the_first_page() {
    let (_temp, mut app) = history_app(201);
    complete_history_page(&mut app);
    app.request_history();
    complete_history_page(&mut app);
    app.history.selected = 200;
    let selected = app
        .history
        .rows()
        .get(200)
        .expect("entry 200")
        .entry
        .id
        .clone();
    app.reduce(|reducer| {
        assert!(reducer.request_status_refresh());
        reducer.request_history();
    });
    complete_history_page(&mut app);
    assert!(app.history.page == PageLoad::Loading);
    complete_history_page(&mut app);
    assert_eq!(
        app.history.selected_entry().map(|entry| entry.id.as_str()),
        Some(selected.as_str())
    );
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
    app.reduce(Reducer::select_history_match);
    assert!(app.history.page == PageLoad::Loading);
    complete_history_page(&mut app);
    assert_eq!(
        app.history.selected_entry().map(|entry| entry.id.as_str()),
        Some(target.as_str())
    );
    assert!(app.history.page != PageLoad::Loading);
}

#[test]
fn open_missing_worktree_file_does_not_toggle_fullscreen_or_create_file() {
    let (temp, mut app) = history_app(0);
    app.settings.editor = Some("true".into());
    app.view = View::History;
    app.diff.open(DiffPreview::loaded(
        DiffTarget::Commit {
            revision: 0,
            id: "commit".into(),
            path: "deleted.rs".into(),
        },
        FileDiff::default(),
    ));
    assert!(app.reduce(|reducer| reducer.handle_history_diff_key(key(KeyCode::Char('o')))));
    assert!(!app.diff.fullscreen);
    assert!(!temp.path().join("deleted.rs").exists());
    assert_eq!(
        app.chrome.message(),
        Some("working-tree file is unavailable: deleted.rs")
    );
}

#[test]
fn status_diff_l_opens_fullscreen_and_escape_returns_to_tree() {
    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    app.status.focus = Focus::Diff;
    press(&mut app, KeyCode::Char('l'));
    assert!(app.diff.fullscreen);
    press(&mut app, KeyCode::Esc);
    assert!(!app.diff.fullscreen);
    assert_eq!(app.status.focus, Focus::Unstaged);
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

fn selected_unstaged(app: &App) -> Option<&[u8]> {
    app.status
        .unstaged_tree
        .selected_file()
        .map(|(path, _)| path)
}

#[test]
fn stale_refresh_replies_are_ignored() {
    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    send(&mut app, Message::Start);
    send(
        &mut app,
        completed(status_reply(1, vec![modified("current")], Vec::new())),
    );
    press(&mut app, KeyCode::Char('R'));
    let failed = |generation| {
        completed(Completion::RefreshFailed {
            generation,
            error: rootcause::Report::new(crate::repository::RepositoryError::Operation(
                "fixture error",
            )),
        })
    };
    let now = Instant::now();
    let metrics = RenderMetrics::default();

    let stale = completed(status_reply(1, vec![modified("stale")], Vec::new()));
    assert!(!app.update(stale, now, 8, metrics).changed);
    assert!(!app.update(failed(1), now, 8, metrics).changed);
    assert_eq!(selected_unstaged(&app), Some(&b"current"[..]));
    assert!(app.chrome.message().is_none());

    send(&mut app, failed(2));
    assert_eq!(app.chrome.message(), Some("fixture error"));
}

#[test]
fn refresh_keeps_the_selected_path() {
    let mut app = App::new(unopened_settings(), View::Status, Instant::now());
    send(&mut app, Message::Start);
    let rows = |first| vec![modified(first), modified("beta")];
    send(
        &mut app,
        completed(status_reply(1, rows("alpha"), Vec::new())),
    );
    app.status.unstaged_tree.select_file(b"beta");
    press(&mut app, KeyCode::Char('R'));
    send(
        &mut app,
        completed(status_reply(2, rows("gamma"), Vec::new())),
    );
    assert_eq!(selected_unstaged(&app), Some(&b"beta"[..]));
}

fn finish_revert_status_refresh(app: &mut TestApp) {
    while app.refresh.status_in_flight {
        let completion = app.next_reply();
        if let Completion::RefreshFailed { error, .. } = &completion {
            panic!("status refresh failed: {error:?}");
        }
        app.complete(completion);
    }
}

#[test]
fn conflicted_revert_is_left_for_git() {
    let temp = tempfile::tempdir().expect("temporary repository");
    let path = temp.path();
    init_repo(path);
    for content in ["before\n", "after\n", "conflict\n"] {
        std::fs::write(path.join("file.txt"), content).expect("write fixture file");
        stage_and_commit(path, "file.txt", content.trim());
    }
    let head = git(path, &["rev-parse", "HEAD"]).trim().to_owned();
    let source = git(path, &["rev-parse", "HEAD^"]).trim().to_owned();
    let mut app = TestApp::new(path.to_path_buf(), View::Status);
    finish_revert_status_refresh(&mut app);

    assert!(app.reduce(|reducer| reducer.request_revert(RevertCommand::PreviewPrepare { source })));
    let reply = app.pump_until_reply(|reply| matches!(reply, Completion::Revert(_)));
    app.complete(reply);
    assert!(app.handle_key(key(KeyCode::Char('y'))));
    let reply = app.pump_until_reply(|reply| matches!(reply, Completion::Revert(_)));
    app.complete(reply);
    finish_revert_status_refresh(&mut app);

    assert_eq!(app.operations.revert, RevertStatus::InProgress);
    assert_eq!(git(path, &["rev-parse", "HEAD"]).trim(), head);
    assert!(path.join(".git/REVERT_HEAD").exists());
    assert_ne!(git(path, &["ls-files", "--unmerged"]), "");
    app.status.focus = Focus::Staged;
    assert!(app.handle_key(key(KeyCode::Char('c'))));
    assert_eq!(app.chrome.message(), Some(REVERT_IN_PROGRESS));
    app.chrome.clear_notice();
    assert!(app.reduce(|reducer| reducer.request_revert(RevertCommand::PreviewPrepare { source: head })));
    assert_eq!(app.chrome.message(), Some(REVERT_IN_PROGRESS));
}
