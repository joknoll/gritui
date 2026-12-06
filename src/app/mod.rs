mod chrome;
mod diff;
mod files;
mod history;
mod input;
mod keymap;
mod notes;
mod operations;
#[cfg(test)]
mod parity;
mod refresh;
mod replies;
mod review;
mod state;
mod status;
pub(crate) mod style;
#[cfg(test)]
mod tests;
mod update;
mod view;
mod widgets;

pub(crate) use chrome::View;
pub(crate) use refresh::RefreshScope;
pub(crate) use review::Draft;
pub(crate) use state::{App, RenderMetrics, RenderState, Settings};
pub(crate) use update::{
    Effect, ExternalError, ExternalReply, ExternalResult, Highlighted, Input, Message,
    RepositoryMessage, SyntaxJob, SyntaxTarget,
};
