mod repository_watcher;
#[cfg(test)]
mod tests;
mod watches;

pub(crate) use repository_watcher::{RepositoryWatcher, WatchEvent};
