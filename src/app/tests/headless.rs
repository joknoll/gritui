//! App sessions driven through messages and test terminal, without workers.
use std::time::Instant;

use crossterm::event::{
    KeyCode::{self, Backspace, Char, Enter, Esc, PageDown, Tab},
    KeyEvent, KeyModifiers,
};
use ratatui::{Terminal, backend::TestBackend};

use crate::app::{
    App, Effect, Message, RefreshScope, RenderMetrics, RenderState, RepositoryMessage, View,
    style::Palette,
    tests::{buffer_text, completed, input, key, modified, status_reply, unopened_settings},
    ui::FrameTime,
    update::Update,
};
use crate::repository::{
    Command, CommitKind, Completion, DiffOrigin, FileDiff, HistoryEntry, HistoryFile, HistoryPage,
    StatusItem,
};

struct Session {
    app: App,
    terminal: Terminal<TestBackend>,
    rendered: RenderState,
    presented: RenderMetrics,
    now: Instant,
}

impl Session {
    fn new(view: View) -> Self {
        let now = Instant::now();
        Self {
            app: App::new(unopened_settings(), view, now),
            terminal: Terminal::new(TestBackend::new(100, 24)).unwrap(),
            rendered: RenderState::default(),
            presented: RenderMetrics::default(),
            now,
        }
    }

    fn with_staged(staged: Vec<StatusItem>) -> Self {
        let mut session = Self::new(View::Status);
        let started = session.send(Message::Start);
        session.complete(status_reply(
            refresh_generation(&started),
            Vec::new(),
            staged,
        ));
        session
    }

    fn with_history(entries: Vec<HistoryEntry>) -> (Self, u64) {
        let mut session = Self::new(View::History);
        let started = session.send(Message::Start);
        let generation = refresh_generation(&started);
        session.complete(status_reply(generation, Vec::new(), Vec::new()));
        session.complete(Completion::History {
            generation,
            cursor: None,
            page: Ok(HistoryPage {
                entries,
                next: None,
            }),
        });
        (session, generation)
    }

    fn send(&mut self, message: Message) -> Update {
        self.send_with_slots(message, 8)
    }

    fn send_with_slots(&mut self, message: Message, slots: usize) -> Update {
        self.app.update(message, self.now, slots, self.presented)
    }

    fn key(&mut self, code: KeyCode) -> Update {
        self.send(input(key(code)))
    }

    fn complete(&mut self, reply: Completion) -> Update {
        self.send(completed(reply))
    }

    fn draw(&mut self) -> String {
        let time = FrameTime {
            now: self.now,
            unix_seconds: 0,
        };
        let palette = Palette::for_test();
        self.terminal
            .draw(|frame| self.app.draw(frame, &mut self.rendered, &palette, time))
            .unwrap();
        self.presented = self.rendered.take_metrics(self.presented);
        buffer_text(self.terminal.backend().buffer())
    }
}

fn refresh_generation(update: &Update) -> u64 {
    update
        .effects
        .iter()
        .find_map(|effect| {
            if let Effect::Repository(Command::Refresh { generation }) = effect {
                return Some(*generation);
            }
            None
        })
        .expect("Status refresh request")
}

fn watched_status_change() -> Message {
    Message::Repository(RepositoryMessage::Changed(RefreshScope::Status))
}

fn watched_ref_change() -> Message {
    Message::Repository(RepositoryMessage::Changed(RefreshScope::History))
}

fn staged_file(index: usize) -> StatusItem {
    modified(&format!("staged-{index:02}.txt"))
}

fn assert_staged_diff(update: &Update, index: usize) {
    assert!(
        matches!(
            update.effects.as_slice(),
            [Effect::Repository(Command::Diff(request))]
                if request.key.staged && request.key.path == staged_file(index).path
        ),
        "expected preview for staged row {index}"
    );
}

#[test]
fn status_pages_by_the_last_drawn_height() {
    let mut session = Session::with_staged((0..40).map(staged_file).collect());
    let short_rows = session.draw().matches("M staged-").count();
    assert!(short_rows > 1);
    let short_stride = short_rows.saturating_sub(1);

    // Focus will enlarge Staged at next draw, not for key in this batch.
    session.key(Tab);
    assert_staged_diff(&session.key(PageDown), short_stride);

    let tall_rows = session.draw().matches("M staged-").count();
    assert!(tall_rows > short_rows);
    assert_staged_diff(
        &session.key(PageDown),
        short_stride.saturating_add(tall_rows.saturating_sub(1)),
    );
}

#[test]
fn help_keeps_the_commit_editor_behind_it_when_preparation_finishes() {
    let mut session = Session::with_staged(vec![staged_file(0)]);
    session.key(Tab);
    assert!(matches!(
        session.key(Char('c')).effects.as_slice(),
        [Effect::Repository(Command::PrepareCommit { amend: false })]
    ));
    session.key(Char('?'));
    session.complete(Completion::PreparedCommit {
        kind: CommitKind::Normal,
        message: "prepared commit subject".into(),
    });
    let help = session.draw();
    assert!(help.contains("K E Y S"));
    assert!(!help.contains("prepared commit subject"));

    session.key(Esc);
    let editor = session.draw();
    assert!(!editor.contains("K E Y S"));
    assert!(editor.contains("prepared commit subject"));
    assert!(matches!(
        session.send(input(KeyEvent::new(Char('s'), KeyModifiers::CONTROL))).effects.as_slice(),
        [Effect::Repository(Command::Commit { kind: CommitKind::Normal, message })]
            if message == "prepared commit subject"
    ));
}

fn history_entry(id: &str, subject: &str) -> HistoryEntry {
    HistoryEntry {
        id: id.into(),
        subject: subject.into(),
        message: subject.into(),
        parents: Vec::new(),
        author: "Test".into(),
        email: "test@example.com".into(),
        time: 0,
        time_offset_minutes: 0,
        decorations: Vec::new(),
        files: Vec::new(),
    }
}

fn assert_history_search(update: &Update, expected_generation: u64, expected_query: &str) {
    assert!(matches!(
        update.effects.as_slice(),
        [Effect::Repository(Command::HistorySearch { generation, query })]
            if *generation == expected_generation && query == expected_query
    ));
}

fn history_matches(generation: u64, query: &str, ids: &[&str]) -> Completion {
    Completion::HistorySearch {
        generation,
        query: query.into(),
        ids: Ok(ids.iter().map(|&id| id.into()).collect()),
    }
}

#[test]
fn history_search_ignores_replies_for_an_old_query_or_generation() {
    let id = "1234567890abcdef1234567890abcdef12345678";
    let (mut session, generation) = Session::with_history(vec![history_entry(id, "Alpha commit")]);
    session.key(Char('/'));
    assert_history_search(&session.key(Char('A')), generation, "A");
    session.key(Backspace);
    assert_history_search(&session.key(Char('B')), generation, "B");
    session.key(Esc);
    assert!(
        !session
            .complete(history_matches(generation, "A", &[id]))
            .changed
    );

    let refreshed = refresh_generation(&session.send(watched_ref_change()));
    session.key(Char('/'));
    assert_history_search(&session.key(Enter), refreshed, "B");
    assert!(
        !session
            .complete(history_matches(generation, "B", &[id]))
            .changed
    );
    session.complete(history_matches(refreshed, "B", &[id]));
    session.complete(Completion::History {
        generation: refreshed,
        cursor: None,
        page: Ok(HistoryPage {
            entries: vec![history_entry(id, "Alpha commit")],
            next: None,
        }),
    });
    assert!(session.draw().contains("search 1 of 1"));
}

#[test]
fn history_search_retries_only_the_latest_unanswered_query() {
    let id = "1234567890abcdef1234567890abcdef12345678";
    let (mut session, generation) = Session::with_history(vec![history_entry(id, "Alpha commit")]);
    session.key(Char('/'));
    assert_history_search(&session.key(Char('A')), generation, "A");
    session.complete(history_matches(generation, "A", &[id]));
    assert!(session.draw().contains("search 1 of 1"));

    assert!(
        session
            .send_with_slots(input(key(Char('B'))), 0)
            .effects
            .is_empty()
    );
    assert!(session.draw().contains("search 0 of 0"));
    session.send_with_slots(input(key(Char('C'))), 0);
    session.key(Esc);
    assert!(session.send_with_slots(Message::Tick, 0).effects.is_empty());
    assert_history_search(&session.send(Message::Tick), generation, "ABC");
    assert!(session.send(Message::Tick).effects.is_empty());

    // Ref change interrupts search, so it is asked again for new generation.
    let refreshed = refresh_generation(&session.send(watched_ref_change()));
    assert_history_search(&session.send(Message::Tick), refreshed, "ABC");

    session.key(Char('/'));
    session.send_with_slots(input(key(Char('D'))), 0);
    session.key(Esc); // Close search input.
    session.key(Esc); // Clear query.
    assert!(session.send(Message::Tick).effects.is_empty());
}

#[test]
fn delayed_search_closes_the_history_action_menu_before_retargeting_it() {
    let a = "1111111111111111111111111111111111111111";
    let b = "2222222222222222222222222222222222222222";
    let (mut session, generation) = Session::with_history(vec![
        history_entry(a, "Alpha commit"),
        history_entry(b, "Beta commit"),
    ]);
    session.key(Char('/'));
    assert_history_search(&session.key(Char('B')), generation, "B");
    session.key(Esc);
    session.key(Char('a'));
    session.key(Char('j')); // Revert
    assert!(session.draw().contains("Commit 11111111"));

    assert!(
        session
            .complete(history_matches(generation, "B", &[b]))
            .changed
    );
    assert!(!session.draw().contains("Soft reset here"));
    // Enter now opens commit details, rather than reverting newly selected commit.
    assert!(session.key(Enter).effects.is_empty());
    session.key(Esc);
    session.key(Char('a'));
    assert!(session.draw().contains("Commit 22222222"));
}

#[test]
fn retired_history_diff_reply_clears_its_loading_label() {
    let id = "1234567890abcdef1234567890abcdef12345678";
    let mut entry = history_entry(id, "Alpha commit");
    entry.files.push(HistoryFile {
        path: b"alpha.rs".to_vec(),
        status: 'M',
    });
    let (mut session, _) = Session::with_history(vec![entry]);
    let opened = session.key(Enter);
    let [
        Effect::Repository(Command::CommitFileDiff {
            origin: DiffOrigin::History,
            revision,
            id,
            path,
        }),
    ] = opened.effects.as_slice()
    else {
        panic!("expected a History diff request");
    };
    assert!(session.draw().contains("Loading commit diff"));
    session.send(watched_status_change());
    let reply = |revision| Completion::CommitFileDiff {
        origin: DiffOrigin::History,
        revision,
        id: id.clone(),
        path: path.clone(),
        result: Ok(FileDiff::default()),
    };
    session.complete(reply(*revision));
    assert!(session.app.diff.file().is_none());
    let screen = session.draw();
    assert!(!screen.contains("Loading commit diff"));
    assert!(screen.contains("Select a file to view its diff"));
}
