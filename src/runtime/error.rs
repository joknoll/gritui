use rootcause::Report;
use thiserror::Error;

/// Failures that end the session; recoverable ones reach the app as replies instead.
#[derive(Debug, Error)]
pub(crate) enum RuntimeError {
    #[error("{0}")]
    Terminal(&'static str),
    #[error("terminal input pump stopped unexpectedly")]
    InputDisconnected,
    #[error("terminal input lock is poisoned")]
    InputLock,
    /// A worker hung up while the session still holds its queue, so it panicked.
    #[error("{0} worker stopped unexpectedly")]
    WorkerStopped(&'static str),
    /// CONTRACT: the app only queues commands into slots `available_repository_slots` reported.
    #[error("repository queue overflowed its reserved slots")]
    RepositoryQueueFull,
}

pub(crate) type RuntimeResult<T> = Result<T, Report<RuntimeError>>;
