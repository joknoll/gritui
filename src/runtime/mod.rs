mod clipboard;
mod event_loop;
mod input;
mod syntax;

pub(crate) use event_loop::{RuntimeError, RuntimeResult, run};
#[cfg(test)]
pub(crate) use {event_loop::Runtime, input::input_message};
