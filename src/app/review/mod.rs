mod state;
#[cfg(test)]
mod tests;
mod update;

pub(crate) use state::Draft;
pub(super) use state::{Anchor, Note, Review, Side, Target, line_anchor, markdown, source_line};
pub(super) use update::{Prefix, diff_note};
