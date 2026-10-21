use crate::{app::App, terminal::Tui};
use anyhow::{Context, Result, bail};
use crossbeam_channel::{Receiver, RecvTimeoutError, SendTimeoutError, Sender, bounded};
use crossterm::event::{self, Event};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const INPUT_CAPACITY: usize = 256;
const INPUT_BATCH: usize = 32;
const POLL_INTERVAL: Duration = Duration::from_millis(50);

pub fn run(app: &mut App) -> Result<()> {
    let pump = InputPump::start();
    let mut tui = Tui::enter().context("initializing terminal")?;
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
                bail!("terminal input pump stopped unexpectedly");
            }
        }
        dirty |= app.drain_background_events();
        dirty |= app.tick();
        if crate::terminal::EXTERNAL_EDITOR_RETURNED.swap(false, Ordering::AcqRel) {
            let cleared = tui
                .terminal
                .clear()
                .context("clearing terminal after external editor");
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

fn draw(tui: &mut Tui, app: &App) -> Result<()> {
    tui.terminal
        .draw(|frame| app.draw(frame))
        .context("drawing terminal UI")?;
    Ok(())
}

fn handle_pump_event(app: &mut App, event: PumpEvent) -> Result<bool> {
    match event {
        PumpEvent::Input(event) => Ok(app.handle(event)),
        PumpEvent::Failure(message) => bail!("terminal input failed: {message}"),
    }
}

enum PumpEvent {
    Input(Event),
    Failure(String),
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
        let thread = thread::spawn(move || pump_input(sender, &thread_stop));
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

fn pump_input(sender: Sender<PumpEvent>, stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        if crate::terminal::EXTERNAL_EDITOR_ACTIVE.load(Ordering::Acquire) {
            thread::sleep(POLL_INTERVAL);
            continue;
        }
        let input = {
            let _input = match crate::terminal::TERMINAL_INPUT.lock() {
                Ok(input) => input,
                Err(_) => {
                    let _ = sender
                        .try_send(PumpEvent::Failure("terminal input lock is poisoned".into()));
                    break;
                }
            };
            match event::poll(POLL_INTERVAL) {
                Ok(false) => Ok(None),
                Ok(true) => event::read().map(Some),
                Err(error) => Err(error),
            }
        };
        match input {
            Ok(Some(event)) => {
                if !send_bounded(&sender, PumpEvent::Input(event), stop) {
                    break;
                }
            }
            Ok(None) => {}
            Err(error) => {
                let _ = sender.try_send(PumpEvent::Failure(error.to_string()));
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
