use crate::app::{App, RenderMetrics, View, history::PageLoad, review};
use crate::error_summary::error_summary;
use crate::highlight::StyledSpan;
use crate::repository::Command;
use crate::repository::{Completion, DiffKey, tracked_file::Request};
use crossterm::event::KeyEvent;
use rootcause::{Report, markers::Dynamic};
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;
use thiserror::Error;

mod completion;
mod input;

const FALLBACK_REFRESH_INTERVAL: Duration = Duration::from_secs(60);

pub(crate) enum Message {
    Start,
    Input(Input),
    Repository(RepositoryMessage),
    Files(crate::repository::tracked_file::FileLoad),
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
    WatchFailed(Report<Dynamic>),
}

/// How much of the repository changed. Merging keeps the larger scope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd)]
pub(crate) enum RefreshScope {
    #[default]
    None,
    Status,
    History,
}

impl RefreshScope {
    pub(crate) fn merge(&mut self, other: Self) {
        if other > *self {
            *self = other;
        }
    }
}

pub(crate) enum Effect {
    Repository(Command),
    Files(crate::repository::tracked_file::Request),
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
    Status {
        generation: u64,
        key: DiffKey,
    },
    History {
        generation: u64,
        id: String,
        path: String,
    },
    FileHistory {
        generation: u64,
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
    #[error("editor failed")]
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
        self.context.now = now;
        self.context.metrics = metrics;
        self.context.repository_slots = repository_slots;
        let changed = match message {
            Message::Start => {
                self.reload();
                if self.view == View::History {
                    self.request_history();
                    self.request_branches();
                }
                true
            }
            Message::Input(input) => match input {
                Input::Key(key) => {
                    let dismissed = self.chrome.message.take().is_some();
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
            Message::Repository(RepositoryMessage::WatchFailed(error)) => {
                self.chrome.message = Some(error_summary(&error));
                true
            }
            Message::Files(reply) => self.complete_files(reply),
            Message::Highlighted(reply) => self.apply_syntax(reply),
            Message::External(reply) => {
                self.complete_external(reply);
                true
            }
            Message::Tick => self.tick(),
        };
        Update {
            changed,
            effects: self.take_effects(),
        }
    }

    pub(super) fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.context.effects)
    }

    /// Queues a command into a slot the runtime reported free, or tells the user the queue is full.
    pub(super) fn queue_repository(&mut self, command: Command) -> Result<(), QueueFull> {
        if self.context.repository_slots == 0 {
            self.chrome.message = Some(QUEUE_FULL.into());
            return Err(QueueFull);
        }
        self.context.repository_slots -= 1;
        self.context.effects.push(Effect::Repository(command));
        Ok(())
    }

    /// The configured external editor; without one, tells the user how to set it.
    pub(super) fn editor_command(&mut self) -> Option<String> {
        if self.settings.editor.is_none() {
            self.chrome.message =
                Some("no editor configured; set editor, $VISUAL, or $EDITOR".into());
        }
        self.settings.editor.clone()
    }

    pub(super) fn reload_files(&mut self) {
        self.context
            .effects
            .push(Effect::Files(self.files.reload()));
    }

    pub(super) fn copy_review(&mut self) -> bool {
        let text = match review::markdown(&self.review.draft) {
            Ok(text) => text,
            Err(error) => {
                self.chrome.message = Some(error_summary(&error));
                return true;
            }
        };
        self.context.effects.push(Effect::CopyReview {
            command: self.settings.clipboard.clone(),
            text,
            draft: self.review.draft.clone(),
        });
        true
    }

    pub(super) fn reload(&mut self) {
        self.refresh.last_fallback = self.context.now;
        self.diff.file = None;
        self.diff.key = None;
        self.diff.discard_approval = None;
        self.request_status_refresh();
    }

    pub(super) fn request_status_refresh(&mut self) -> bool {
        if self.view == View::Files {
            self.reload_files();
        }
        self.refresh.generation = self.refresh.generation.wrapping_add(1);
        if self.history.page == PageLoad::Loading {
            self.history.page = PageLoad::Idle;
        }
        if self
            .queue_repository(Command::Refresh {
                generation: self.refresh.generation,
            })
            .is_ok()
        {
            self.operations.busy = true;
            self.refresh.status_in_flight = true;
            true
        } else {
            false
        }
    }

    pub(super) fn schedule_external_refresh(&mut self, refresh: RefreshScope) {
        self.refresh.pending.merge(refresh);
        self.flush_external_refresh();
    }

    fn flush_external_refresh(&mut self) {
        if self.refresh.status_in_flight || matches!(self.refresh.pending, RefreshScope::None) {
            return;
        }
        let refresh = std::mem::take(&mut self.refresh.pending);
        let refresh_history = matches!(refresh, RefreshScope::History)
            && (self.view == View::History || !self.history.entries.is_empty());
        if self.request_status_refresh() {
            if refresh_history {
                self.request_history();
            }
            // The refresh advances the generation and can obsolete a branch
            // list already requested by the checkout completion.
            if self.history.branches_open {
                self.request_branches();
            }
        } else if !self.refresh.status_in_flight {
            self.refresh.pending.merge(refresh);
        }
    }

    pub(in crate::app) fn tick(&mut self) -> bool {
        let operation_active = self.operations.running();
        let fallback_due = self.context.now.duration_since(self.refresh.last_fallback)
            >= FALLBACK_REFRESH_INTERVAL;
        if fallback_due {
            self.refresh.last_fallback = self.context.now;
            self.schedule_external_refresh(RefreshScope::History);
        }
        operation_active || fallback_due
    }
}
