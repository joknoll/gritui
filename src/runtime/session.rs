use crossbeam_channel::{Receiver, RecvTimeoutError, TryRecvError, TrySendError};
use rootcause::{Report, prelude::ResultExt};
use std::{
    num::NonZeroUsize,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use thiserror::Error;

use super::{
    clipboard::ClipboardWorker,
    input::{InputGate, InputPump, PumpEvent, input_message},
    syntax::SyntaxWorker,
    terminal::{self, AlternateScreen, TerminalError, TerminalResult},
    watch::{RepositoryWatcher, WatchEvent},
};
use crate::{
    app::{
        App, Effect, ExternalError, ExternalReply, ExternalResult, Message, RenderState,
        RepositoryMessage,
    },
    repository::{RepositoryWorker, TrackedFileWorker},
};

const INPUT_BATCH: usize = 32;
const COMPLETION_BATCH: usize = 32;
pub(super) const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Failures that end the session; recoverable ones reach the app as replies instead.
#[derive(Debug, Error)]
pub(crate) enum RuntimeError {
    #[error("{0}")]
    Terminal(&'static str),
    #[error("terminal input pump stopped unexpectedly")]
    InputDisconnected,
    #[error("terminal input lock is poisoned")]
    InputLock,
    /// A worker hung up while the session still holds its queue, so it panicked.
    #[error("{0} worker stopped unexpectedly")]
    WorkerStopped(&'static str),
    /// CONTRACT: the app only queues commands into slots `available_repository_slots` reported.
    #[error("repository queue overflowed its reserved slots")]
    RepositoryQueueFull,
}

pub(crate) type RuntimeResult<T> = Result<T, Report<RuntimeError>>;

pub(crate) fn run(app: &mut App, root: PathBuf) -> RuntimeResult<()> {
    let mut runtime = Runtime::start(root);
    runtime.dispatch(app, Message::Start)?;
    let mut screen =
        AlternateScreen::enter().context(RuntimeError::Terminal("initializing terminal"))?;
    // Declared after the screen so it drops first: the reader is stopped and joined
    // before the terminal is restored, and cannot consume input meant for the shell.
    let pump = InputPump::start(Arc::clone(&runtime.input));
    runtime.draw(&mut screen, app)?;

    while !app.quit {
        let mut dirty = runtime.receive_input(app, &pump)?;
        if !app.quit && matches!(runtime.clipboard_phase, ClipboardPhase::Idle) {
            dirty |= runtime.drain_background(app)?;
            dirty |= runtime.dispatch(app, Message::Tick)?;
        }
        if std::mem::take(&mut runtime.editor_returned) {
            screen.terminal.clear().context(RuntimeError::Terminal(
                "clearing terminal after external editor",
            ))?;
            runtime.input.paused.store(false, Ordering::Release);
            dirty = true;
        }
        if dirty && !app.quit {
            runtime.draw(&mut screen, app)?;
        }
    }
    Ok(())
}

pub(crate) struct Runtime {
    pub(crate) repository: RepositoryWorker,
    files: TrackedFileWorker,
    syntax: SyntaxWorker,
    watcher: RepositoryWatcher,
    render: RenderState,
    input: Arc<InputGate>,
    editor_returned: bool,
    clipboard: ClipboardWorker,
    clipboard_phase: ClipboardPhase,
}

enum ClipboardPhase {
    Idle,
    Copying,
    Replay(NonZeroUsize),
}

impl ClipboardPhase {
    fn replay(count: usize) -> Self {
        NonZeroUsize::new(count).map_or(Self::Idle, Self::Replay)
    }
}

impl Runtime {
    pub(crate) fn start(root: PathBuf) -> Self {
        Self {
            repository: RepositoryWorker::start(root.clone()),
            files: TrackedFileWorker::start(root.clone()),
            syntax: SyntaxWorker::start(),
            watcher: RepositoryWatcher::start(root),
            render: RenderState::default(),
            input: Arc::new(InputGate::default()),
            editor_returned: false,
            clipboard: ClipboardWorker::start(),
            clipboard_phase: ClipboardPhase::Idle,
        }
    }

    fn receive_input(&mut self, app: &mut App, pump: &InputPump) -> RuntimeResult<bool> {
        let mut changed = false;
        let queued = match self.clipboard_phase {
            ClipboardPhase::Copying => {
                changed = self.receive_clipboard(app, POLL_INTERVAL)?;
                if matches!(self.clipboard_phase, ClipboardPhase::Copying) {
                    return Ok(changed);
                }
                // Replay the bounded queue snapshot before a background reply can retarget a key.
                let count = pump.events.len();
                self.clipboard_phase = ClipboardPhase::replay(count);
                count
            }
            ClipboardPhase::Replay(remaining) => remaining.get(),
            ClipboardPhase::Idle => {
                let first = match pump.events.recv_timeout(POLL_INTERVAL) {
                    Ok(first) => first,
                    Err(RecvTimeoutError::Timeout) => return Ok(false),
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(Report::new(RuntimeError::InputDisconnected));
                    }
                };
                changed = self.handle_pump_event(app, first)?;
                INPUT_BATCH - 1
            }
        };
        for _ in 0..queued {
            if app.quit
                || self.editor_returned
                || matches!(self.clipboard_phase, ClipboardPhase::Copying)
            {
                break;
            }
            let Ok(next) = pump.events.try_recv() else {
                break;
            };
            if let ClipboardPhase::Replay(remaining) = self.clipboard_phase {
                self.clipboard_phase = ClipboardPhase::replay(remaining.get() - 1);
            }
            changed |= self.handle_pump_event(app, next)?;
        }
        Ok(changed)
    }

    pub(crate) fn receive_clipboard(
        &mut self,
        app: &mut App,
        timeout: Duration,
    ) -> RuntimeResult<bool> {
        match self.clipboard.replies.recv_timeout(timeout) {
            Ok(reply) => {
                self.clipboard_phase = ClipboardPhase::Idle;
                self.dispatch(app, Message::External(reply))
            }
            Err(RecvTimeoutError::Timeout) => Ok(false),
            Err(RecvTimeoutError::Disconnected) => {
                Err(Report::new(RuntimeError::WorkerStopped("clipboard")))
            }
        }
    }

    fn handle_pump_event(&mut self, app: &mut App, event: PumpEvent) -> RuntimeResult<bool> {
        match event {
            PumpEvent::Input(event) => {
                input_message(event).map_or(Ok(false), |message| self.dispatch(app, message))
            }
            PumpEvent::Failure(report) => Err(report),
        }
    }

    fn draw(&mut self, screen: &mut AlternateScreen, app: &App) -> RuntimeResult<()> {
        self.render.unix_seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map_or_default(|time| time.as_secs());
        screen
            .terminal
            .draw(|frame| app.draw(frame, &mut self.render))
            .context(RuntimeError::Terminal("drawing terminal UI"))?;
        Ok(())
    }

    pub(crate) fn dispatch(&mut self, app: &mut App, message: Message) -> RuntimeResult<bool> {
        let update = app.update(
            message,
            Instant::now(),
            self.available_repository_slots(),
            self.render.metrics,
        );
        Ok(self.run_effects(app, update.effects)? || update.changed)
    }

    pub(crate) fn available_repository_slots(&self) -> usize {
        let commands = &self.repository.commands;
        // Only the runtime sends commands; the worker can only increase this budget during update.
        commands
            .capacity()
            .unwrap_or_default()
            .saturating_sub(commands.len())
    }

    pub(crate) fn run_effects(
        &mut self,
        app: &mut App,
        effects: Vec<Effect>,
    ) -> RuntimeResult<bool> {
        let mut changed = false;
        for effect in effects {
            let reply = match effect {
                Effect::Repository(command) => {
                    if let Err(error) = self.repository.commands.try_send(command) {
                        let context = match error {
                            TrySendError::Full(_) => RuntimeError::RepositoryQueueFull,
                            TrySendError::Disconnected(_) => {
                                RuntimeError::WorkerStopped("repository")
                            }
                        };
                        return Err(Report::new(context));
                    }
                    continue;
                }
                Effect::Files(request) => {
                    self.files.request(request);
                    continue;
                }
                Effect::EditText {
                    command,
                    text,
                    target,
                } => ExternalReply::Edited {
                    target,
                    result: self.with_editor(|| terminal::edit_text(&command, &text))?,
                },
                Effect::EditWorktree {
                    command,
                    path,
                    relative,
                    line,
                } => {
                    let result = match worktree_target(path, relative, line) {
                        Ok(target) => {
                            self.with_editor(|| terminal::edit_file(&command, &target))?
                        }
                        Err(error) => Err(error),
                    };
                    ExternalReply::WorktreeEdited(result)
                }
                Effect::Highlight(job) => {
                    self.syntax.submit(job);
                    continue;
                }
                Effect::CopyReview {
                    command,
                    text,
                    draft,
                } => {
                    let Some(reply) = self.clipboard.copy(command, text, draft)? else {
                        self.clipboard_phase = ClipboardPhase::Copying;
                        continue;
                    };
                    reply
                }
            };
            changed |= self.dispatch(app, Message::External(reply))?;
        }
        Ok(changed)
    }

    /// Hands the terminal to an editor. Only a terminal that cannot be restored is fatal.
    fn with_editor<T>(
        &mut self,
        edit: impl FnOnce() -> TerminalResult<T>,
    ) -> RuntimeResult<ExternalResult<T>> {
        self.input.paused.store(true, Ordering::Release);
        let _reading = self
            .input
            .reading
            .lock()
            .map_err(|_| Report::new(RuntimeError::InputLock))?;
        self.editor_returned = true;
        match edit() {
            Err(error) if matches!(error.current_context(), TerminalError::Restore(_)) => {
                Err(error.context(RuntimeError::Terminal("external editor")))
            }
            result => Ok(result.context(ExternalError::Editor)),
        }
    }

    fn drain_background(&mut self, app: &mut App) -> RuntimeResult<bool> {
        let mut changed = false;
        for _ in 0..COMPLETION_BATCH {
            let Some(reply) = received(&self.repository.completions, "repository")? else {
                break;
            };
            changed |= self.dispatch(
                app,
                Message::Repository(RepositoryMessage::Completed(reply)),
            )?;
        }
        // The watcher stops on its own after reporting a failure; refresh then falls back to polling.
        for _ in 0..COMPLETION_BATCH {
            let Ok(event) = self.watcher.events.try_recv() else {
                break;
            };
            changed |= self.dispatch(app, Message::Repository(watch_message(event)))?;
        }
        for _ in 0..COMPLETION_BATCH {
            let Some(reply) = received(&self.files.completions, "files")? else {
                break;
            };
            changed |= self.dispatch(app, Message::Files(reply))?;
        }
        for _ in 0..COMPLETION_BATCH {
            let Some(reply) = received(&self.syntax.replies, "syntax")? else {
                break;
            };
            changed |= self.dispatch(app, Message::Highlighted(reply))?;
        }
        Ok(changed)
    }
}

/// The next queued reply, if any; a worker that hung up is fatal.
fn received<T>(replies: &Receiver<T>, worker: &'static str) -> RuntimeResult<Option<T>> {
    match replies.try_recv() {
        Ok(reply) => Ok(Some(reply)),
        Err(TryRecvError::Empty) => Ok(None),
        Err(TryRecvError::Disconnected) => Err(Report::new(RuntimeError::WorkerStopped(worker))),
    }
}

fn worktree_target(path: PathBuf, relative: String, line: Option<u32>) -> ExternalResult<PathBuf> {
    if !path.is_file() {
        return Err(Report::new(ExternalError::WorktreeUnavailable(relative)));
    }
    let mut target = path.into_os_string();
    if let Some(line) = line {
        target.push(format!(":{line}"));
    }
    Ok(PathBuf::from(target))
}

fn watch_message(event: WatchEvent) -> RepositoryMessage {
    match event {
        WatchEvent::Changed(scope) => RepositoryMessage::Changed(scope),
        WatchEvent::Failed(error) => RepositoryMessage::WatchFailed(error.into_dynamic()),
    }
}
