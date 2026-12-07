mod events;
mod paths;
#[cfg(test)]
mod tests;

pub(crate) use events::{RepositoryWatcher, WatchError, WatchEvent};
