use crate::{app::App, terminal::Tui};
use crossbeam_channel::{Receiver, RecvTimeoutError, SendTimeoutError, Sender, bounded};
use crossterm::event::{self, Event};
use rootcause::{Report, prelude::ResultExt};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use thiserror::Error;

const INPUT_CAPACITY: usize = 256;
const INPUT_BATCH: usize = 32;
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
}

pub(crate) type RuntimeResult<T> = Result<T, Report<RuntimeError>>;

pub fn run(app: &mut App) -> RuntimeResult<()> {
    let pump = InputPump::start();
    let mut tui = Tui::enter().context(RuntimeError::Terminal("initializing terminal"))?;
    draw(&mut tui, app)?;

    while !app.quit {
        let mut dirty = false;
        match pump.events.recv_timeout(POLL_INTERVAL) {
            Ok(first) => {
                dirty |= handle_pump_event(app, first)?;
                for _ in 1..INPUT_BATCH {
                    let Ok(next) = pump.events.try_recv() else {
                        break;
                    };
                    dirty |= handle_pump_event(app, next)?;
                    if app.quit {
                        break;
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Report::new(RuntimeError::Disconnected));
            }
        }
        dirty |= app.drain_background_events();
        dirty |= app.tick();
        if crate::terminal::EXTERNAL_EDITOR_RETURNED.swap(false, Ordering::AcqRel) {
            let cleared = tui.terminal.clear().context(RuntimeError::Terminal(
                "clearing terminal after external editor",
            ));
            crate::terminal::EXTERNAL_EDITOR_ACTIVE.store(false, Ordering::Release);
            cleared?;
            dirty = true;
        }
        if dirty && !app.quit {
            draw(&mut tui, app)?;
        }
    }
    Ok(())
}

fn draw(tui: &mut Tui, app: &App) -> RuntimeResult<()> {
    tui.terminal
        .draw(|frame| app.draw(frame))
        .context(RuntimeError::Terminal("drawing terminal UI"))?;
    Ok(())
}

fn handle_pump_event(app: &mut App, event: PumpEvent) -> RuntimeResult<bool> {
    match event {
        PumpEvent::Input(event) => Ok(app.handle(event)),
        PumpEvent::Failure(report) => Err(report),
    }
}

enum PumpEvent {
    Input(Event),
    Failure(Report<RuntimeError>),
}

struct InputPump {
    events: Receiver<PumpEvent>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl InputPump {
    fn start() -> Self {
        let (sender, events) = bounded(INPUT_CAPACITY);
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = thread::spawn(move || pump_input(&sender, &thread_stop));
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

fn pump_input(sender: &Sender<PumpEvent>, stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        if crate::terminal::EXTERNAL_EDITOR_ACTIVE.load(Ordering::Acquire) {
            thread::sleep(POLL_INTERVAL);
            continue;
        }
        let input = {
            let Ok(_input) = crate::terminal::TERMINAL_INPUT.lock() else {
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
