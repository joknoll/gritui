use crate::{
    app::review::Draft,
    app::{App, Effect, ExternalReply, Input, Message, RenderState, RepositoryMessage},
    files,
    repository::RepositoryWorker,
    terminal::{self, Tui},
    watcher::RepositoryWatcher,
};
use crossbeam_channel::{Receiver, RecvTimeoutError, SendTimeoutError, Sender, bounded};
use crossterm::event::{self, Event, KeyEventKind};
use rootcause::{Report, prelude::ResultExt};
use std::{
    io::Write,
    num::NonZeroUsize,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use thiserror::Error;

const INPUT_CAPACITY: usize = 256;
const INPUT_BATCH: usize = 32;
const COMPLETION_BATCH: usize = 32;
const POLL_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Debug, Error)]
pub(crate) enum RuntimeError {
    #[error("{0}")]
    Terminal(&'static str),
    #[error("terminal input pump stopped unexpectedly")]
    Disconnected,
    #[error("terminal input lock is poisoned")]
    InputLock,
    #[error("external editor exited with {0}")]
    EditorExit(std::process::ExitStatus),
    #[error("restoring {0} after external editor")]
    RestoreTerminal(&'static str),
    #[error("working-tree file is unavailable: {0}")]
    WorktreeUnavailable(String),
    #[error("repository worker disconnected")]
    RepositoryDisconnected,
    #[error("clipboard command exited with {0}")]
    ClipboardExit(std::process::ExitStatus),
    #[error("clipboard export failed")]
    ClipboardFailed,
    #[error("clipboard queue is unavailable")]
    ClipboardUnavailable,
    #[error("clipboard worker stopped during export")]
    ClipboardDisconnected,
}

pub(crate) type RuntimeResult<T> = Result<T, Report<RuntimeError>>;

pub fn run(app: &mut App, root: PathBuf) -> RuntimeResult<()> {
    let mut runtime = Runtime::start(root);
    runtime.dispatch(app, Message::Start)?;
    let pump = InputPump::start(Arc::clone(&runtime.input));
    let mut tui = Tui::enter().context(RuntimeError::Terminal("initializing terminal"))?;
    runtime.draw(&mut tui, app)?;

    while !app.quit {
        let mut dirty = runtime.receive_input(app, &pump)?;
        if !app.quit && matches!(runtime.clipboard_phase, ClipboardPhase::Idle) {
            dirty |= runtime.drain_background(app)?;
            dirty |= runtime.dispatch(app, Message::Tick)?;
        }
        if std::mem::take(&mut runtime.editor_returned) {
            tui.terminal.clear().context(RuntimeError::Terminal(
                "clearing terminal after external editor",
            ))?;
            runtime.input.paused.store(false, Ordering::Release);
            dirty = true;
        }
        if dirty && !app.quit {
            runtime.draw(&mut tui, app)?;
        }
    }
    Ok(())
}

pub(crate) struct Runtime {
    pub(crate) repository: RepositoryWorker,
    files: files::Worker,
    watcher: RepositoryWatcher,
    render: RenderState,
    input: Arc<InputGate>,
    editor_returned: bool,
    clipboard: Sender<ClipboardJob>,
    clipboard_replies: Receiver<ExternalReply>,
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

struct ClipboardJob {
    command: String,
    text: String,
    draft: Draft,
}

impl Runtime {
    pub(crate) fn start(root: PathBuf) -> Self {
        let (clipboard, jobs) = bounded::<ClipboardJob>(1);
        let (replies, clipboard_replies) = crossbeam_channel::unbounded();
        thread::spawn(move || {
            while let Ok(job) = jobs.recv() {
                let result = copy_review(&job.command, &job.text);
                if replies
                    .send(ExternalReply::ReviewCopied {
                        draft: job.draft,
                        result,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            repository: RepositoryWorker::start(root.clone()),
            files: files::Worker::start(root.clone()),
            watcher: RepositoryWatcher::start(root),
            render: RenderState::default(),
            input: Arc::new(InputGate::default()),
            editor_returned: false,
            clipboard,
            clipboard_replies,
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
                        return Err(Report::new(RuntimeError::Disconnected));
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
        match self.clipboard_replies.recv_timeout(timeout) {
            Ok(reply) => {
                self.clipboard_phase = ClipboardPhase::Idle;
                self.dispatch(app, Message::External(reply))
            }
            Err(RecvTimeoutError::Timeout) => Ok(false),
            Err(RecvTimeoutError::Disconnected) => {
                Err(Report::new(RuntimeError::ClipboardDisconnected))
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

    fn draw(&mut self, tui: &mut Tui, app: &App) -> RuntimeResult<()> {
        self.render.unix_seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map_or_default(|time| time.as_secs());
        tui.terminal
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
                    self.repository
                        .commands
                        .try_send(command)
                        .map_err(|_| Report::new(RuntimeError::RepositoryDisconnected))?;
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
                Effect::CopyReview {
                    command,
                    text,
                    draft,
                } => {
                    match self.clipboard.try_send(ClipboardJob {
                        command,
                        text,
                        draft,
                    }) {
                        Ok(()) => {
                            self.clipboard_phase = ClipboardPhase::Copying;
                            continue;
                        }
                        Err(error) => ExternalReply::ReviewCopied {
                            draft: error.into_inner().draft,
                            result: Err(Report::new(RuntimeError::ClipboardUnavailable)),
                        },
                    }
                }
            };
            changed |= self.dispatch(app, Message::External(reply))?;
        }
        Ok(changed)
    }

    fn with_editor<T>(
        &mut self,
        edit: impl FnOnce() -> RuntimeResult<T>,
    ) -> RuntimeResult<RuntimeResult<T>> {
        self.input.paused.store(true, Ordering::Release);
        let _reading = self
            .input
            .reading
            .lock()
            .map_err(|_| Report::new(RuntimeError::InputLock))?;
        self.editor_returned = true;
        match edit() {
            Err(error) if matches!(error.current_context(), RuntimeError::RestoreTerminal(_)) => {
                Err(error)
            }
            result => Ok(result),
        }
    }

    fn drain_background(&mut self, app: &mut App) -> RuntimeResult<bool> {
        let mut changed = false;
        for _ in 0..COMPLETION_BATCH {
            let Ok(reply) = self.repository.completions.try_recv() else {
                break;
            };
            changed |= self.dispatch(
                app,
                Message::Repository(RepositoryMessage::Completed(reply)),
            )?;
        }
        for _ in 0..COMPLETION_BATCH {
            let Ok(event) = self.watcher.events.try_recv() else {
                break;
            };
            changed |=
                self.dispatch(app, Message::Repository(RepositoryMessage::Changed(event)))?;
        }
        for _ in 0..COMPLETION_BATCH {
            let Ok(reply) = self.files.completions.try_recv() else {
                break;
            };
            changed |= self.dispatch(app, Message::Files(reply))?;
        }
        Ok(changed)
    }
}

pub(crate) fn input_message(event: Event) -> Option<Message> {
    let input = match event {
        Event::Key(key) if key.kind != KeyEventKind::Release => Input::Key(key),
        Event::Paste(text) => Input::Paste(text),
        Event::Resize(_, _) => Input::Resize,
        _ => return None,
    };
    Some(Message::Input(input))
}

fn worktree_target(path: PathBuf, relative: String, line: Option<u32>) -> RuntimeResult<PathBuf> {
    if !path.is_file() {
        return Err(Report::new(RuntimeError::WorktreeUnavailable(relative)));
    }
    let mut target = path.into_os_string();
    if let Some(line) = line {
        target.push(format!(":{line}"));
    }
    Ok(PathBuf::from(target))
}

fn copy_review(command: &str, text: &str) -> RuntimeResult<()> {
    let mut child = Command::new(command)
        .args(["--type", "text/markdown"])
        .stdin(Stdio::piped())
        .spawn()
        .context(RuntimeError::ClipboardFailed)
        .attach_with(|| format!("starting {command}"))?;
    let written = child
        .stdin
        .take()
        .expect("child stdin was configured as piped")
        .write_all(text.as_bytes());
    let status = child.wait();
    written
        .context(RuntimeError::ClipboardFailed)
        .attach("writing markdown")?;
    let status = status
        .context(RuntimeError::ClipboardFailed)
        .attach("waiting for clipboard command")?;
    if !status.success() {
        return Err(Report::new(RuntimeError::ClipboardExit(status)));
    }
    Ok(())
}

enum PumpEvent {
    Input(Event),
    Failure(Report<RuntimeError>),
}

#[derive(Default)]
struct InputGate {
    paused: AtomicBool,
    reading: Mutex<()>,
}

struct InputPump {
    events: Receiver<PumpEvent>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl InputPump {
    fn start(input: Arc<InputGate>) -> Self {
        let (sender, events) = bounded(INPUT_CAPACITY);
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = thread::spawn(move || pump_input(&sender, &thread_stop, &input));
        Self {
            events,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for InputPump {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn pump_input(sender: &Sender<PumpEvent>, stop: &AtomicBool, input: &InputGate) {
    while !stop.load(Ordering::Acquire) {
        if input.paused.load(Ordering::Acquire) {
            thread::sleep(POLL_INTERVAL);
            continue;
        }
        let input = {
            let Ok(_input) = input.reading.lock() else {
                let _ = sender.try_send(PumpEvent::Failure(Report::new(RuntimeError::InputLock)));
                break;
            };
            match event::poll(POLL_INTERVAL) {
                Ok(false) => Ok(None),
                Ok(true) => event::read().map(Some),
                Err(error) => Err(error),
            }
        };
        match input {
            Ok(Some(event)) => {
                if !send_bounded(sender, PumpEvent::Input(event), stop) {
                    break;
                }
            }
            Ok(None) => {}
            Err(error) => {
                let _ = sender.try_send(PumpEvent::Failure(
                    Report::<_>::new(error)
                        .context(RuntimeError::Terminal("reading terminal input")),
                ));
                break;
            }
        }
    }
}

fn send_bounded(sender: &Sender<PumpEvent>, mut event: PumpEvent, stop: &AtomicBool) -> bool {
    loop {
        match sender.send_timeout(event, POLL_INTERVAL) {
            Ok(()) => return true,
            Err(SendTimeoutError::Timeout(returned)) if !stop.load(Ordering::Acquire) => {
                event = returned;
            }
            Err(SendTimeoutError::Timeout(_) | SendTimeoutError::Disconnected(_)) => return false,
        }
    }
}
