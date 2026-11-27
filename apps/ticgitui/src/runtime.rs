use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::Duration,
};

use crossterm::event::{self, Event};
use rootcause::{Report, prelude::ResultExt};
use thiserror::Error;

use crate::{
    app::{self, Change, Effect, Message, State},
    board::{AuthorNames, BoardHitMap},
    input,
    store::{Job, Repository, Snapshot, TicketError},
    terminal::Tui,
    view,
};

const WAIT: Duration = Duration::from_millis(25);
const INPUT_CAPACITY: usize = 64;

#[derive(Debug, Error)]
pub(crate) enum RunError {
    #[error("resolving current directory")]
    CurrentDirectory,
    #[error("opening ticket board")]
    Open,
    #[error("{0}")]
    Terminal(&'static str),
    #[error("{0}")]
    Worker(&'static str),
}

pub(crate) type RunResult<T> = Result<T, Report<RunError>>;
type Reply = Result<Snapshot, Report<TicketError>>;

pub(crate) fn run(cwd: PathBuf) -> RunResult<()> {
    let (worker, authors) = Worker::start(cwd.clone())?;
    let mut runtime = Runtime {
        tui: Tui::enter()?,
        worker,
        hits: BoardHitMap::default(),
        pending_input: VecDeque::new(),
        active: ActiveJob::Idle,
    };
    let result = runtime.run(&mut State::new(cwd, authors));
    let restored = runtime.tui.pause();
    let worker_stopped = runtime.worker.stop();
    result.and(restored).and(worker_stopped)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveJob {
    Idle,
    Store,
    Editor,
}

struct Runtime {
    tui: Tui,
    worker: Worker,
    hits: BoardHitMap,
    pending_input: VecDeque<Event>,
    active: ActiveJob,
}

impl Runtime {
    fn run(&mut self, state: &mut State) -> RunResult<()> {
        self.start_job(Job::List)?;
        self.draw(state)?;
        loop {
            let Some(message) = self.next_message(state)? else {
                continue;
            };
            match app::update(state, message) {
                Change::Unchanged => {}
                Change::Redraw => self.draw(state)?,
                Change::Perform(Effect::Quit) | Change::RedrawAndPerform(Effect::Quit) => {
                    return Ok(());
                }
                Change::Perform(Effect::Store(job)) => self.start_job(job)?,
                Change::RedrawAndPerform(Effect::Store(job)) => {
                    self.draw(state)?;
                    self.start_job(job)?;
                }
            }
        }
    }

    fn next_message(&mut self, state: &State) -> RunResult<Option<Message>> {
        if self.active != ActiveJob::Idle {
            let mut wait = Duration::ZERO;
            if self.active == ActiveJob::Editor || self.pending_input.len() == INPUT_CAPACITY {
                wait = WAIT;
            }
            if let Some(reply) = self.worker.reply(wait)? {
                if self.active == ActiveJob::Editor {
                    self.tui.resume()?;
                }
                self.active = ActiveJob::Idle;
                return Ok(Some(Message::Completed(reply)));
            }
            if !wait.is_zero() {
                return Ok(None);
            }
        }
        if self.active == ActiveJob::Idle
            && let Some(event) = self.pending_input.pop_front()
        {
            return Ok(input::message(&event, state, &self.hits));
        }
        if !event::poll(WAIT).context(RunError::Terminal("waiting for terminal input"))? {
            return Ok(None);
        }
        let event = event::read().context(RunError::Terminal("reading terminal input"))?;
        if matches!(event, Event::Resize(..)) {
            self.draw(state)?;
            return Ok(None);
        }
        // A queued key uses the state after the preceding write, just as it would in a synchronous board.
        if self.active != ActiveJob::Idle {
            self.pending_input.push_back(event);
            return Ok(None);
        }
        Ok(input::message(&event, state, &self.hits))
    }

    fn start_job(&mut self, job: Job) -> RunResult<()> {
        self.active = ActiveJob::Store;
        if matches!(job, Job::Edit { .. }) {
            self.tui.pause()?;
            self.active = ActiveJob::Editor;
        }
        self.worker
            .jobs
            .send(job)
            .context(RunError::Worker("submitting ticket job"))
    }

    fn draw(&mut self, state: &State) -> RunResult<()> {
        self.tui
            .terminal
            .draw(|frame| self.hits = view::draw(state, frame))
            .context(RunError::Terminal("drawing ticket board"))?;
        Ok(())
    }
}

struct Worker {
    jobs: Sender<Job>,
    replies: Receiver<Reply>,
    thread: thread::JoinHandle<()>,
}

impl Worker {
    fn start(path: PathBuf) -> RunResult<(Self, AuthorNames)> {
        let (jobs, requests) = mpsc::channel();
        let (answered, replies) = mpsc::channel();
        let (opened, ready) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("ticgit-store".into())
            .spawn(move || {
                let repository = Repository::open(&path)
                    .attach_with(|| format!("repository: {}", path.display()));
                let (repository, authors) = match repository {
                    Ok(opened) => opened,
                    Err(error) => {
                        let _ = opened.send(Err(error));
                        return;
                    }
                };
                if opened.send(Ok(authors)).is_err() {
                    return;
                }
                // The session owns thread-local Git state and stays on this thread until the request channel closes.
                for job in requests {
                    let result = repository
                        .run(job, &path)
                        .attach_with(|| format!("repository: {}", path.display()));
                    if answered.send(result).is_err() {
                        break;
                    }
                }
            })
            .context(RunError::Worker("starting ticket worker"))?;
        let authors = ready
            .recv()
            .context(RunError::Worker("waiting for ticket worker"))?
            .context(RunError::Open)?;
        Ok((
            Self {
                jobs,
                replies,
                thread,
            },
            authors,
        ))
    }

    fn reply(&self, wait: Duration) -> RunResult<Option<Reply>> {
        match self.replies.recv_timeout(wait) {
            Ok(reply) => Ok(Some(reply)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(error) => Err(error).context(RunError::Worker("receiving ticket job result")),
        }
    }

    fn stop(self) -> RunResult<()> {
        drop(self.jobs);
        self.thread
            .join()
            .map_err(|_| Report::new(RunError::Worker("ticket worker panicked")))
    }
}
