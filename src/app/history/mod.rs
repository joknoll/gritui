mod branches;
mod detail;
pub(super) mod graph;
mod state;
#[cfg(test)]
pub(in crate::app) mod tests;
mod update;

pub(super) use detail::HistoryFocus;
pub(super) use state::{HistoryAction, HistoryInput, HistoryInputKind, HistoryState, PageLoad};
