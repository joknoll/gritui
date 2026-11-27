//! Synchronous Git operations from `GitUI`, using git2 and gix.

mod error;
mod git2_hooks;
mod progress;
pub mod sync;

pub use crate::{
    error::{Error, Result},
    progress::ProgressPercent,
    sync::{
        diff::{DiffLine, FileDiff},
        status::{StatusItem, StatusItemType},
    },
};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

/// helper function to calculate the hash of an arbitrary type that implements the `Hash` trait
fn hash<T: Hash + ?Sized>(v: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    v.hash(&mut hasher);
    hasher.finish()
}
