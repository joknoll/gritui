//! Application model and its reducer.
//!
//! `App` holds one state value per feature (`status`, `history`, `tickets`, ...). Message
//! builds `Reducer`, and each feature adds `impl Reducer` blocks in its `update.rs`. To keep
//! that shared reducer from turning every feature into every other feature's business:
//!
//! - Feature changes another feature's state only through a method that the owning state
//!   type names for that purpose, such as `notes.reset()` or `status.set_head(..)`, never by
//!   assigning its fields. UI in `ui/` reads state and writes only render bookkeeping.
//! - Status line goes through `chrome.notify(..)` with `Notice` tone, never string field.
//! - Overlays go through `overlay`: `open_prompt` and `open_menu` for shared one-line prompt
//!   and numbered menu, `open_overlay` for the rest, `close_overlay` to close. Feature names
//!   what prompt or menu is for and handles its submission; editing, selection and paste are
//!   shared, and every text field edits through `text::TextBuffer`.
//! - `handle_key` consumes `g` chord prefix once per key: views read `Reducer::after_g` and
//!   arm the prefix with `chrome.await_g()`.
//! - Items used only inside a feature are `pub(in crate::app::<feature>)`.
mod chrome;
mod diff;
mod files;
mod history;
mod input;
mod keymap;
mod notes;
mod operations;
mod overlay;
mod picker;
mod refresh;
mod replies;
mod review;
mod state;
mod status;
#[cfg(test)]
mod tests;
mod text;
mod tickets;
// Presentation lives under `app` so it can read crate-private application model.
pub(crate) mod ui;
mod update;
pub(crate) use ui::style;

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
