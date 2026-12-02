mod state;
#[cfg(test)]
mod tests;
mod update;

pub(crate) use state::{Anchor, Draft, Note, Review, Side, Target, markdown, source_line};
pub(super) use update::{Prefix, diff_note};
