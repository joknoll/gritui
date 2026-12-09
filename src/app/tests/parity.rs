//! Application behavior at the message, effect and terminal boundaries, without live workers.
use std::time::Instant;

use crossterm::event::{
    KeyCode::{self, Backspace, Char, Enter, Esc, PageDown, Tab},
    KeyEvent, KeyModifiers,
};
use ratatui::{Terminal, backend::TestBackend, buffer::Cell};
use rootcause::Report;

use crate::app::{
    App, Effect, ExternalReply, Input, Message, RefreshScope, RenderMetrics, RenderState,
    RepositoryMessage, View,
    style::Palette,
    tests::unopened_settings,
    ui::FrameTime,
    update::{EditTarget, Update},
};
use crate::repository::{
    Command, CommitKind, Completion, DiffOrigin, FileDiff, HistoryEntry, HistoryFile, HistoryPage,
    RepositoryError, RevertStatus, StatusItem, StatusItemType,
    files::{FileLoad, FilesError, Request},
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
        session.complete(status(refresh_generation(&started), staged));
        session
    }

    fn with_history(entries: Vec<HistoryEntry>) -> (Self, u64) {
        let mut session = Self::new(View::History);
        let started = session.send(Message::Start);
        let generation = refresh_generation(&started);
        session.complete(status(generation, Vec::new()));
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
        self.send(key(code, KeyModifiers::NONE))
    }

    fn complete(&mut self, reply: Completion) -> Update {
        self.send(Message::Repository(RepositoryMessage::Completed(reply)))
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
        self.terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(Cell::symbol)
            .collect()
    }
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> Message {
    Message::Input(Input::Key(KeyEvent::new(code, modifiers)))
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

fn status(generation: u64, staged: Vec<StatusItem>) -> Completion {
    Completion::Status {
        head: "fixture-head".into(),
        tracking: String::new(),
        generation,
        unstaged: Vec::new(),
        staged,
        revert: RevertStatus::None,
    }
}

fn staged_file(index: usize) -> StatusItem {
    StatusItem {
        path: format!("staged-{index:02}.txt"),
        status: StatusItemType::Modified,
    }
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
fn status_pages_by_last_drawn_height_and_keeps_it_across_a_files_draw() {
    let mut session = Session::with_staged((0..40).map(staged_file).collect());
    let short_rows = session.draw().matches("M staged-").count();
    assert!(short_rows > 1);
    let short_stride = short_rows.saturating_sub(1);

    // Focus will enlarge Staged at the next Status draw, not for a key in this batch.
    session.key(Tab);
    assert_staged_diff(&session.key(PageDown), short_stride);

    session.key(Char('3'));
    assert!(session.draw().contains("Tracked files"));
    session.key(Char('1'));
    // Files did not draw a Status list, so returning before a redraw still uses its old size.
    let second_page = short_stride.saturating_mul(2);
    assert_staged_diff(&session.key(PageDown), second_page);

    let tall_rows = session.draw().matches("M staged-").count();
    assert!(tall_rows > short_rows);
    assert_staged_diff(
        &session.key(PageDown),
        second_page.saturating_add(tall_rows.saturating_sub(1)),
    );
}

#[test]
fn full_repository_queue_refuses_status_refresh_but_replaces_the_files_read() {
    let failure = |request: &Request, message| {
        Message::Files(FileLoad::Failed {
            request: request.clone(),
            error: Report::new(FilesError::Operation(message)),
        })
    };
    for view in [View::Status, View::Files] {
        let mut session = Session::new(view);
        let started = session.send(Message::Start);
        session.complete(status(refresh_generation(&started), Vec::new()));
        let refused = session.send_with_slots(watched_status_change(), 0);
        assert!(
            session
                .draw()
                .contains("repository operation queue is full")
        );
        match (view, started.effects.as_slice(), refused.effects.as_slice()) {
            (View::Status, [Effect::Repository(Command::Refresh { .. })], []) => {}
            (
                View::Files,
                [
                    Effect::Files(old),
                    Effect::Repository(Command::Refresh { .. }),
                ],
                [Effect::Files(current)],
            ) => {
                assert!(!session.send(failure(old, "obsolete Files reply")).changed);
                assert!(
                    session
                        .send(failure(current, "current Files reply"))
                        .changed
                );
                assert!(session.draw().contains("current Files reply"));
            }
            _ => panic!("expected only Files to reload with no repository slots"),
        }
    }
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

    assert!(!session.key(Char('2')).changed);
    assert!(
        !session
            .send(Message::Input(Input::Paste("covered paste".into())))
            .changed
    );
    session.key(Esc);
    let editor = session.draw();
    assert!(!editor.contains("K E Y S"));
    assert!(editor.contains("prepared commit subject"));
    assert!(matches!(
        session.send(key(Char('s'), KeyModifiers::CONTROL)).effects.as_slice(),
        [Effect::Repository(Command::Commit { kind: CommitKind::Normal, message })]
            if message == "prepared commit subject"
    ));
}

#[test]
fn a_deferred_preview_cannot_take_a_trailing_key_until_tick_reveals_it() {
    let mut session = Session::new(View::Status);
    let reword = session.send(Message::External(ExternalReply::Edited {
        target: EditTarget::Commit {
            id: "12345678".into(),
            previous_message: "old subject".into(),
        },
        result: Ok("new subject".into()),
    }));
    let [Effect::Repository(Command::PrepareReword { revision, .. })] = reword.effects.as_slice()
    else {
        panic!("expected reword preview request");
    };
    session.key(Char('p'));
    session.complete(Completion::RewordPrepared {
        revision: *revision,
        result: Ok("Rewrite the selected commit?".into()),
    });
    let push = session.draw();
    assert!(push.contains("Confirm push"));
    assert!(!push.contains("Rewrite history"));

    session.key(Char('n'));
    assert!(session.key(Enter).effects.is_empty());
    assert!(!session.draw().contains("Rewrite history"));

    assert!(session.send(Message::Tick).changed);
    assert!(session.draw().contains("Rewrite the selected commit?"));
    assert!(matches!(
        session.key(Enter).effects.as_slice(),
        [Effect::Repository(Command::ApplyReword { preview, .. })] if preview == revision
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
fn history_search_a_b_a_matches_query_and_refresh_generation_not_typing_order() {
    let id = "1234567890abcdef1234567890abcdef12345678";
    let (mut session, generation) = Session::with_history(vec![history_entry(id, "Alpha commit")]);
    session.key(Char('/'));
    assert_history_search(&session.key(Char('A')), generation, "A");
    session.key(Backspace);
    assert_history_search(&session.key(Char('B')), generation, "B");
    session.key(Backspace);
    assert_history_search(&session.key(Char('A')), generation, "A");
    session.key(Esc);

    // The first A is eligible again before the last A has answered.
    assert!(
        session
            .complete(history_matches(generation, "A", &[id]))
            .changed
    );
    assert!(
        !session
            .complete(history_matches(generation, "B", &[]))
            .changed
    );
    assert!(session.draw().contains("search 1 of 1"));

    let refreshed = refresh_generation(&session.send(watched_status_change()));
    session.key(Char('/'));
    assert_history_search(&session.key(Enter), refreshed, "A");
    assert!(
        !session
            .complete(history_matches(generation, "A", &[]))
            .changed
    );
    assert!(session.draw().contains("search 1 of 1"));
    assert!(
        session
            .complete(history_matches(refreshed, "A", &[]))
            .changed
    );
    assert!(session.draw().contains("search 0 of 0"));
}

#[test]
fn history_search_clears_old_matches_and_retries_only_the_latest_denied_query() {
    let id = "1234567890abcdef1234567890abcdef12345678";
    let (mut session, generation) = Session::with_history(vec![history_entry(id, "Alpha commit")]);
    session.key(Char('/'));
    assert_history_search(&session.key(Char('A')), generation, "A");
    session.complete(history_matches(generation, "A", &[id]));
    assert!(session.draw().contains("search 1 of 1"));

    let refused = session.send_with_slots(key(Char('B'), KeyModifiers::NONE), 0);
    assert!(refused.changed && refused.effects.is_empty());
    assert!(session.draw().contains("search 0 of 0"));
    let overwritten = session.send_with_slots(key(Char('C'), KeyModifiers::NONE), 0);
    assert!(overwritten.changed && overwritten.effects.is_empty());
    session.key(Esc);
    assert!(!session.key(Char('n')).changed);
    assert!(
        !session
            .complete(history_matches(generation, "A", &[id]))
            .changed
    );

    let blocked = session.send_with_slots(Message::Tick, 0);
    assert!(!blocked.changed && blocked.effects.is_empty());
    assert_history_search(&session.send(Message::Tick), generation, "ABC");
    assert!(session.send(Message::Tick).effects.is_empty());

    let failed = session.complete(Completion::HistorySearch {
        generation,
        query: "ABC".into(),
        ids: Err(Report::new(RepositoryError::Operation(
            "fixture search failure",
        ))),
    });
    assert!(failed.changed && failed.effects.is_empty());
    let screen = session.draw();
    assert!(screen.contains("fixture search failure"));
    assert!(screen.contains("search 0 of 0"));
    assert!(session.send(Message::Tick).effects.is_empty());
}

#[test]
fn history_search_retries_an_interrupted_request_but_not_a_cleared_query() {
    let (mut session, generation) = Session::with_history(Vec::new());
    session.key(Char('/'));
    assert_history_search(&session.key(Char('A')), generation, "A");
    session.key(Esc);
    let refreshed = refresh_generation(&session.send(watched_status_change()));
    assert!(
        !session
            .complete(history_matches(generation, "A", &[]))
            .changed
    );
    assert_history_search(&session.send(Message::Tick), refreshed, "A");

    session.key(Char('/'));
    let refused = session.send_with_slots(key(Char('B'), KeyModifiers::NONE), 0);
    assert!(refused.changed && refused.effects.is_empty());
    session.key(Esc); // Close the search input.
    session.key(Esc); // Clear the pending query.
    assert!(
        !session
            .complete(history_matches(refreshed, "A", &[]))
            .changed
    );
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
    // Enter now opens the commit details, rather than reverting the newly selected commit.
    assert!(session.key(Enter).effects.is_empty());
    session.key(Esc);
    session.key(Char('a'));
    assert!(session.draw().contains("Commit 22222222"));
}

#[test]
fn retired_history_diff_reply_redraws_its_loading_label_without_applying_the_payload() {
    let id = "1234567890abcdef1234567890abcdef12345678";
    let mut entry = history_entry(id, "Alpha commit");
    entry.files.push(HistoryFile {
        path: b"alpha.rs".to_vec(),
        status: 'M',
    });
    let (mut session, generation) = Session::with_history(vec![entry]);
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
    let refreshed = refresh_generation(&session.send(watched_status_change()));
    assert_ne!(refreshed, generation);
    let reply = |revision| Completion::CommitFileDiff {
        origin: DiffOrigin::History,
        revision,
        id: id.clone(),
        path: path.clone(),
        result: Ok(FileDiff::default()),
    };
    let unrelated = session.complete(reply(revision.wrapping_add(1)));
    assert!(!unrelated.changed && unrelated.effects.is_empty());
    let stale = session.complete(reply(*revision));
    assert!(stale.changed && stale.effects.is_empty());
    assert!(session.app.diff.file().is_none());
    let screen = session.draw();
    assert!(!screen.contains("Loading commit diff"));
    assert!(screen.contains("Select a file to view its diff"));
}
