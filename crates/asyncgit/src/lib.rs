//! Synchronous Git operations from GitUI, using git2 and gix.

#![forbid(missing_docs)]
#![deny(
	mismatched_lifetime_syntaxes,
	unused_imports,
	unused_must_use,
	dead_code,
	unstable_name_collisions,
	unused_assignments,
	deprecated
)]
#![deny(clippy::all, clippy::perf, clippy::nursery, clippy::pedantic)]
#![deny(
	clippy::filetype_is_file,
	clippy::cargo,
	clippy::unwrap_used,
	clippy::panic,
	clippy::match_like_matches_macro,
	clippy::needless_update
	//TODO: get this in someday since expect still leads us to crashes sometimes
	// clippy::expect_used
)]
#![allow(
	clippy::module_name_repetitions,
	clippy::must_use_candidate,
	clippy::missing_errors_doc,
	clippy::empty_docs,
	clippy::unnecessary_debug_formatting
)]
//TODO:
#![allow(
	clippy::significant_drop_tightening,
	clippy::missing_panics_doc,
	clippy::multiple_crate_versions
)]

mod error;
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

/// No-op retained for callers built without libgit2 tracing.
pub const fn register_tracing_logging() -> bool {
	true
}
