mod chrome;
mod diff;
mod error_message;
mod files;
mod history;
mod notes;
mod operations;
mod review;
mod state;
mod status;
#[cfg(test)]
mod tests;
mod update;
mod view;

pub(crate) use chrome::View;
pub(crate) use review::Draft;
pub(crate) use state::{App, RenderMetrics, RenderState};
pub(crate) use update::{
    Effect, ExternalReply, Highlighted, Input, Message, RefreshScope, RepositoryMessage, SyntaxJob,
    SyntaxTarget,
};
