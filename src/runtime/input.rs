use crossbeam_channel::{Receiver, SendTimeoutError, Sender, bounded};
use crossterm::event::{self, Event, KeyEventKind};
use rootcause::Report;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use super::error::RuntimeError;
use crate::app::{Input, Message};

const INPUT_CAPACITY: usize = 256;
pub(super) const POLL_INTERVAL: Duration = Duration::from_millis(50);

pub(crate) fn input_message(event: Event) -> Option<Message> {
    let input = match event {
        Event::Key(key) if key.kind != KeyEventKind::Release => Input::Key(key),
        Event::Paste(text) => Input::Paste(text),
        Event::Resize(_, _) => Input::Resize,
        Event::Key(_) | Event::FocusGained | Event::FocusLost | Event::Mouse(_) => return None,
    };
    Some(Message::Input(input))
}

pub(super) enum PumpEvent {
    Input(Event),
    Failure(Report<RuntimeError>),
}

#[derive(Default)]
pub(super) struct InputGate {
    pub(super) paused: AtomicBool,
    pub(super) reading: Mutex<()>,
}

pub(super) struct InputPump {
    pub(super) events: Receiver<PumpEvent>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl InputPump {
    pub(super) fn start(input: Arc<InputGate>) -> Self {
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
            // A panic has already run the panic hook; teardown still needs to finish.
            drop(thread.join());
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
                report_failure(sender, Report::new(RuntimeError::InputLock));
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
                report_failure(
                    sender,
                    Report::<_>::new(error)
                        .context(RuntimeError::Terminal("reading terminal input")),
                );
                break;
            }
        }
    }
}

/// Preserve nonblocking exit on a fatal error. If the queue is full, a session
/// that keeps reading sees a disconnect after queued input instead of this report.
fn report_failure(sender: &Sender<PumpEvent>, report: Report<RuntimeError>) {
    drop(sender.try_send(PumpEvent::Failure(report)));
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

#[cfg(test)]
mod tests {
    use crossbeam_channel::TryRecvError;

    use super::{Event, PumpEvent, Report, RuntimeError, bounded, report_failure};

    #[test]
    fn fatal_error_is_queued_when_there_is_room() {
        let (sender, receiver) = bounded(1);
        report_failure(&sender, Report::new(RuntimeError::InputLock));
        assert!(matches!(
            receiver.try_recv(),
            Ok(PumpEvent::Failure(report)) if matches!(report.current_context(), RuntimeError::InputLock)
        ));
    }

    #[test]
    fn fatal_error_does_not_evict_input_when_full() {
        let (sender, receiver) = bounded(1);
        assert!(
            sender
                .try_send(PumpEvent::Input(Event::FocusGained))
                .is_ok()
        );
        report_failure(&sender, Report::new(RuntimeError::InputLock));
        drop(sender);
        assert!(matches!(
            receiver.try_recv(),
            Ok(PumpEvent::Input(Event::FocusGained))
        ));
        assert!(matches!(
            receiver.try_recv(),
            Err(TryRecvError::Disconnected)
        ));
    }
}
