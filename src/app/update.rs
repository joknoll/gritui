use crate::app::chrome::Notice;
use crate::app::{App, RefreshScope, RenderMetrics, View, review};
use crate::highlight::StyledSpan;
use crate::repository::Command;
use crate::repository::{Completion, StatusDiffRequest, files::Request};
use crossterm::event::KeyEvent;
use rootcause::{Report, markers::Dynamic};
use std::path::PathBuf;
use std::time::Instant;
use thiserror::Error;

pub(crate) enum Message {
    Start,
    Input(Input),
    Repository(RepositoryMessage),
    Files(crate::repository::files::FileLoad),
    Highlighted(Highlighted),
    External(ExternalReply),
    Tick,
}

pub(crate) enum Input {
    Key(KeyEvent),
    Paste(String),
    Resize,
}

pub(crate) enum RepositoryMessage {
    Completed(Completion),
    Changed(RefreshScope),
    /// The local `TicGit` store changed.
    TicketsChanged,
    WatchFailed(Report<Dynamic>),
}

pub(crate) enum Effect {
    Repository(Command),
    Files(Request),
    EditText {
        command: String,
        text: String,
        target: EditTarget,
    },
    EditWorktree {
        command: String,
        path: PathBuf,
        relative: String,
        line: Option<u32>,
    },
    Highlight(SyntaxJob),
    CopyReview {
        command: String,
        text: String,
        draft: review::Draft,
    },
}

pub(crate) struct SyntaxJob {
    pub(crate) target: SyntaxTarget,
    /// Repository-relative path; only its name selects the language.
    pub(crate) path: PathBuf,
    pub(crate) text: String,
}

pub(crate) struct Highlighted {
    pub(crate) target: SyntaxTarget,
    pub(crate) syntax: Vec<Vec<StyledSpan>>,
}

/// Identifies the pane a highlight was requested for, so an obsolete reply is dropped.
pub(crate) enum SyntaxTarget {
    Status(StatusDiffRequest),
    BranchComparison {
        revision: u64,
    },
    CommitSource {
        revision: u64,
    },
    History {
        generation: u64,
        revision: u64,
        id: String,
        path: String,
    },
    FileHistory {
        revision: u64,
        id: String,
        path: String,
    },
    Source {
        request: Request,
        path: Vec<u8>,
        snapshot: u64,
    },
}

pub(crate) enum EditTarget {
    Note,
    /// A ticket's title on the first line, then its description.
    Ticket {
        id: String,
        previous: String,
    },
    Commit {
        id: String,
        previous_message: String,
    },
}

pub(crate) enum ExternalReply {
    Edited {
        target: EditTarget,
        result: ExternalResult<String>,
    },
    WorktreeEdited(ExternalResult<()>),
    ReviewCopied {
        draft: review::Draft,
        result: ExternalResult<()>,
    },
}

/// Failures of external commands, shown in the UI; the command's own report is the cause.
#[derive(Debug, Error)]
pub(crate) enum ExternalError {
    #[error("working-tree file is unavailable: {0}")]
    WorktreeUnavailable(String),
    #[error("external editor failed")]
    Editor,
    #[error("clipboard export failed")]
    Clipboard,
}

pub(crate) type ExternalResult<T> = Result<T, Report<ExternalError>>;

const QUEUE_FULL: &str = "repository operation queue is full";

/// Every repository queue slot is taken; the command was not sent.
pub(in crate::app) struct QueueFull;

pub(crate) struct Update {
    pub(crate) changed: bool,
    pub(crate) effects: Vec<Effect>,
}

impl App {
    pub(crate) fn update(
        &mut self,
        message: Message,
        now: Instant,
        repository_slots: usize,
        metrics: RenderMetrics,
    ) -> Update {
        let mut reducer = Reducer::new(self, now, repository_slots, metrics);
        let changed = reducer.reduce(message);
        Update {
            changed,
            effects: reducer.effects,
        }
    }
}

/// The runtime inputs and queued effects of one update, borrowing the durable state in place.
pub(super) struct Reducer<'a> {
    pub(super) app: &'a mut App,
    pub(super) now: Instant,
    repository_slots: usize,
    pub(super) metrics: RenderMetrics,
    pub(super) effects: Vec<Effect>,
    /// Whether the key being handled follows a `g`, completing a `gg` chord.
    pub(super) after_g: bool,
}

impl<'a> Reducer<'a> {
    pub(super) const fn new(
        app: &'a mut App,
        now: Instant,
        repository_slots: usize,
        metrics: RenderMetrics,
    ) -> Self {
        Self {
            app,
            now,
            repository_slots,
            metrics,
            effects: Vec::new(),
            after_g: false,
        }
    }

    fn reduce(&mut self, message: Message) -> bool {
        match message {
            Message::Start => {
                self.reload();
                match self.app.view {
                    View::History => {
                        self.request_history();
                        self.request_branches();
                    }
                    View::Tickets => self.request_tickets(),
                    View::Status | View::Files => {}
                }
                true
            }
            Message::Input(input) => match input {
                Input::Key(key) => {
                    let dismissed = self.app.chrome.dismiss_notice();
                    self.handle_key(key) || dismissed
                }
                Input::Paste(text) => self.handle_paste(&text),
                Input::Resize => true,
            },
            Message::Repository(RepositoryMessage::Completed(reply)) => self.complete(reply),
            Message::Repository(RepositoryMessage::Changed(scope)) => {
                self.schedule_external_refresh(scope);
                true
            }
            Message::Repository(RepositoryMessage::TicketsChanged) => {
                self.tickets_changed();
                false
            }
            Message::Repository(RepositoryMessage::WatchFailed(error)) => {
                self.app.chrome.notify(Notice::report(&error));
                true
            }
            Message::Files(reply) => self.complete_files(reply),
            Message::Highlighted(reply) => self.apply_syntax(reply),
            Message::External(reply) => {
                self.complete_external(reply);
                true
            }
            Message::Tick => self.tick(),
        }
    }

    pub(super) const fn has_repository_capacity(&self) -> bool {
        self.repository_slots > 0
    }

    /// Queues a command into a slot the runtime reported free, or tells the user the queue is full.
    pub(super) fn queue_repository(&mut self, command: Command) -> Result<(), QueueFull> {
        let Some(slots) = self.repository_slots.checked_sub(1) else {
            self.app.chrome.notify(Notice::error(QUEUE_FULL));
            return Err(QueueFull);
        };
        self.repository_slots = slots;
        self.effects.push(Effect::Repository(command));
        Ok(())
    }

    /// Offer a read whose caller keeps the previous data if the queue is full.
    /// Admission already posts the reason; the feature's existing trigger retries it.
    pub(super) fn offer_read(&mut self, command: Command) {
        match self.queue_repository(command) {
            Ok(()) | Err(QueueFull) => (),
        }
    }

    /// The configured external editor; without one, tells the user how to set it.
    pub(super) fn editor_command(&mut self) -> Option<String> {
        if self.app.settings.editor.is_none() {
            self.app
                .chrome
                .notify("no editor configured; set editor, $VISUAL, or $EDITOR");
        }
        self.app.settings.editor.clone()
    }

    pub(super) fn reload_files(&mut self) {
        self.effects.push(Effect::Files(self.app.files.reload()));
    }

    pub(super) fn copy_review(&mut self) -> bool {
        let text = match review::markdown(self.app.review.draft()) {
            Ok(text) => text,
            Err(error) => {
                self.app.chrome.notify(Notice::report(&error));
                return true;
            }
        };
        self.effects.push(Effect::CopyReview {
            command: self.app.settings.clipboard.clone(),
            text,
            draft: self.app.review.draft().clone(),
        });
        true
    }
}
