use crossbeam_channel::{Receiver, RecvTimeoutError, TryRecvError, TrySendError};
use rootcause::{Report, prelude::ResultExt};
use std::{
    num::NonZeroUsize,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use super::{
    clipboard::ClipboardWorker,
    error::{RuntimeError, RuntimeResult},
    input::{InputGate, InputPump, POLL_INTERVAL, PumpEvent, input_message},
    syntax::SyntaxWorker,
    terminal::{self, AlternateScreen, TerminalError, TerminalResult},
    watch::{RepositoryWatcher, WatchEvent},
};
use crate::{
    app::{
        App, Effect, ExternalError, ExternalReply, ExternalResult, Message, RenderMetrics,
        RepositoryMessage,
        ui::{FrameTime, RenderState, style::Palette},
    },
    repository::{RepositoryWorker, TrackedFileWorker},
};

const INPUT_BATCH: usize = 32;
const COMPLETION_BATCH: usize = 32;

pub(crate) fn run(app: &mut App, root: PathBuf) -> RuntimeResult<()> {
    let mut runtime = Runtime::start(root);
    runtime.dispatch(app, Message::Start)?;
    let mut screen =
        AlternateScreen::enter().context(RuntimeError::Terminal("initializing terminal"))?;
    let palette = Palette::new(terminal::probe_colors(), &crate::highlight::theme_colors());
    // Declared after the screen so it drops first: the reader is stopped and joined
    // before the terminal is restored, and cannot consume input meant for the shell.
    let pump = InputPump::start(Arc::clone(&runtime.input));
    runtime.draw(&mut screen, app, &palette)?;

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
            runtime.draw(&mut screen, app, &palette)?;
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
    presented: RenderMetrics,
    last_update: Instant,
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
            presented: RenderMetrics::default(),
            last_update: Instant::now(),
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
                self.clipboard_phase = remaining
                    .get()
                    .checked_sub(1)
                    .map_or(ClipboardPhase::Idle, ClipboardPhase::replay);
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

    fn draw(
        &mut self,
        screen: &mut AlternateScreen,
        app: &App,
        palette: &Palette,
    ) -> RuntimeResult<()> {
        let unix_seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map_or_default(|time| time.as_secs());
        let time = FrameTime {
            now: self.last_update,
            unix_seconds,
        };
        screen
            .terminal
            .draw(|frame| app.draw(frame, &mut self.render, palette, time))
            .context(RuntimeError::Terminal("drawing terminal UI"))?;
        self.presented = self.render.take_metrics(self.presented);
        Ok(())
    }

    pub(crate) fn dispatch(&mut self, app: &mut App, message: Message) -> RuntimeResult<bool> {
        self.dispatch_with_reservations(app, message, 0)
    }

    fn dispatch_with_reservations(
        &mut self,
        app: &mut App,
        message: Message,
        reserved: usize,
    ) -> RuntimeResult<bool> {
        self.last_update = Instant::now();
        let update = app.update(
            message,
            self.last_update,
            (reserved..self.available_repository_slots()).len(),
            self.presented,
        );
        Ok(self.run_effects_in_batch(app, update.effects, reserved)? || update.changed)
    }

    pub(crate) fn available_repository_slots(&self) -> usize {
        let commands = &self.repository.commands;
        // Only the runtime sends commands; the worker can only increase this budget during update.
        (commands.len()..commands.capacity().unwrap_or_default()).len()
    }

    #[cfg(test)]
    pub(crate) fn run_effects(
        &mut self,
        app: &mut App,
        effects: Vec<Effect>,
    ) -> RuntimeResult<bool> {
        self.run_effects_in_batch(app, effects, 0)
    }

    fn run_effects_in_batch(
        &mut self,
        app: &mut App,
        effects: Vec<Effect>,
        outer_reservations: usize,
    ) -> RuntimeResult<bool> {
        // An immediate editor or clipboard result is dispatched in order, but cannot take
        // a slot that the outer update already reserved for a later sibling effect.
        let mut reserved = outer_reservations
            .checked_add(
                effects
                    .iter()
                    .filter(|effect| matches!(effect, Effect::Repository(_)))
                    .count(),
            )
            .ok_or_else(|| Report::new(RuntimeError::RepositoryQueueFull))?;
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
                    reserved = reserved
                        .checked_sub(1)
                        .ok_or_else(|| Report::new(RuntimeError::RepositoryQueueFull))?;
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
            changed |= self.dispatch_with_reservations(app, Message::External(reply), reserved)?;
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
            .map_err(|_poisoned_read_guard| Report::new(RuntimeError::InputLock))?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{EditTarget, Settings, View},
        fixture::init_repo,
        repository::Completion,
    };

    #[test]
    fn immediate_reply_cannot_spend_an_outer_effects_reserved_slot() {
        let temp = tempfile::tempdir().unwrap();
        init_repo(temp.path());
        let root = temp.path().to_path_buf();
        let mut runtime = Runtime::start(root.clone());
        let mut app = App::new(
            Settings {
                root,
                clipboard: String::new(),
                editor: None,
                status_pane_percent: 32,
            },
            View::Status,
            Instant::now(),
        );
        let edited = || {
            Message::External(ExternalReply::Edited {
                target: EditTarget::Commit {
                    id: "fixture".into(),
                    previous_message: "subject".into(),
                },
                result: Ok("new subject".into()),
            })
        };
        let preview = || {
            Message::Repository(RepositoryMessage::Completed(Completion::RewordPrepared {
                revision: 1,
                result: Ok("Rewrite the subject?".into()),
            }))
        };
        let reserved = runtime.available_repository_slots();
        assert!(reserved > 0);
        runtime
            .dispatch_with_reservations(&mut app, edited(), reserved)
            .unwrap();
        assert!(!runtime.dispatch(&mut app, preview()).unwrap());
        runtime.dispatch(&mut app, edited()).unwrap();
        assert!(runtime.dispatch(&mut app, preview()).unwrap());
    }
}
