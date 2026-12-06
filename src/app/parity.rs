//! Application behavior at the message, effect and terminal boundaries, without live workers.
use std::time::Instant;

use crossterm::event::{
    KeyCode::{self, Backspace, Char, Enter, Esc, PageDown, Tab},
    KeyEvent, KeyModifiers,
};
use ratatui::{Terminal, backend::TestBackend, buffer::Cell};
use rootcause::Report;

use super::{
    App, Effect, ExternalReply, Input, Message, RefreshScope, RenderMetrics, RenderState,
    RepositoryMessage, View,
    style::Palette,
    tests::unopened_settings,
    ui::FrameTime,
    update::{EditTarget, Update},
};
use crate::repository::{
    Command, CommitKind, Completion, HistoryEntry, HistoryPage, RevertStatus, StatusItem,
    StatusItemType,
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

#[test]
fn history_search_a_b_a_matches_query_and_refresh_generation_not_typing_order() {
    let mut session = Session::new(View::History);
    let started = session.send(Message::Start);
    let generation = refresh_generation(&started);
    session.complete(status(generation, Vec::new()));
    let id = "1234567890abcdef1234567890abcdef12345678";
    session.complete(Completion::History {
        generation,
        cursor: None,
        page: Ok(HistoryPage {
            entries: vec![HistoryEntry {
                id: id.into(),
                subject: "Alpha commit".into(),
                message: "Alpha commit".into(),
                parents: Vec::new(),
                author: "Test".into(),
                email: "test@example.com".into(),
                time: 0,
                time_offset_minutes: 0,
                decorations: Vec::new(),
                files: Vec::new(),
            }],
            next: None,
        }),
    });
    let assert_search = |update: &Update, expected_generation, expected_query: &str| {
        assert!(matches!(
            update.effects.as_slice(),
            [Effect::Repository(Command::HistorySearch { generation, query })]
                if *generation == expected_generation && query == expected_query
        ));
    };
    session.key(Char('/'));
    assert_search(&session.key(Char('A')), generation, "A");
    session.key(Backspace);
    assert_search(&session.key(Char('B')), generation, "B");
    session.key(Backspace);
    assert_search(&session.key(Char('A')), generation, "A");
    session.key(Esc);

    let reply = |generation, query: &str, ids| Completion::HistorySearch {
        generation,
        query: query.into(),
        ids: Ok(ids),
    };
    // The first A is eligible again before the last A has answered.
    assert!(
        session
            .complete(reply(generation, "A", vec![id.into()]))
            .changed
    );
    assert!(!session.complete(reply(generation, "B", Vec::new())).changed);
    assert!(session.draw().contains("search 1 of 1"));

    let refreshed = refresh_generation(&session.send(watched_status_change()));
    session.key(Char('/'));
    assert_search(&session.key(Enter), refreshed, "A");
    assert!(!session.complete(reply(generation, "A", Vec::new())).changed);
    assert!(session.draw().contains("search 1 of 1"));
    assert!(session.complete(reply(refreshed, "A", Vec::new())).changed);
    assert!(session.draw().contains("search 0 of 0"));
}
