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
#[cfg(test)]
mod tests;
// Presentation is nested for read-only access to the crate-private application model.
#[path = "../ui/mod.rs"]
pub(crate) mod ui;
mod update;
pub(crate) use ui::style;
#[cfg(test)]
use ui::widgets;

pub(crate) use chrome::View;
pub(crate) use refresh::RefreshScope;
pub(crate) use review::Draft;
pub(crate) use state::{App, RenderMetrics, Settings};
#[cfg(test)]
pub(crate) use ui::RenderState;
#[cfg(test)]
pub(crate) use update::EditTarget;
pub(crate) use update::{
    Effect, ExternalError, ExternalReply, ExternalResult, Highlighted, Input, Message,
    RepositoryMessage, SyntaxJob, SyntaxTarget,
};
