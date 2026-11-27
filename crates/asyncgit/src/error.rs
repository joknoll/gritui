use std::{num::TryFromIntError, string::FromUtf8Error};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum GixError {
    #[error("gix::discover error: {0}")]
    Discover(#[from] Box<gix::discover::Error>),

    #[error("gix::pathspec::init::Error error: {0}")]
    PathspecInit(#[from] Box<gix::pathspec::init::Error>),

    #[error("gix::reference::head_tree_id::Error error: {0}")]
    ReferenceHeadTreeId(#[from] gix::reference::head_tree_id::Error),

    #[error("gix::status::Error error: {0}")]
    Status(#[from] Box<gix::status::Error>),

    #[error("gix::status::into_iter::Error error: {0}")]
    StatusIntoIter(#[from] Box<gix::status::into_iter::Error>),

    #[error("gix::status::tree_index::Error error: {0}")]
    StatusTreeIndex(#[from] Box<gix::status::tree_index::Error>),

    #[error("gix::worktree::open_index::Error error: {0}")]
    WorktreeOpenIndex(#[from] Box<gix::worktree::open_index::Error>),
}

#[derive(Error, Debug)]
pub enum Error {
    #[error("`{0}`")]
    Generic(String),

    #[error("git: no head found")]
    NoHead,

    #[error("git: remote url not found")]
    UnknownRemote,

    #[error("git: inconclusive remotes")]
    NoDefaultRemoteFound,

    #[error("git: work dir error")]
    NoWorkDir,

    #[error("io error:{0}")]
    Io(#[from] std::io::Error),

    #[error("git error:{0}")]
    Git(#[from] git2::Error),

    #[error("git config error: {0}")]
    GitConfig(String),

    #[error("utf8 error:{0}")]
    Utf8Conversion(#[from] FromUtf8Error),

    #[error("TryFromInt error:{0}")]
    IntConversion(#[from] TryFromIntError),

    #[error("EasyCast error:{0}")]
    EasyCast(#[from] easy_cast::Error),

    #[error("git hook error: {0}")]
    Hooks(#[from] crate::git2_hooks::HooksError),

    #[error("sign builder error: {0}")]
    SignBuilder(#[from] crate::sync::sign::SignBuilderError),

    #[error("sign error: {0}")]
    Sign(#[from] crate::sync::sign::SignError),

    #[error("gix error:{0}")]
    Gix(#[from] GixError),

    #[error("amend error: config commit.gpgsign=true detected.\ngpg signing is not supported for amending non-last commits")]
    SignAmendNonLastCommit,
}

pub type Result<T> = std::result::Result<T, Error>;

impl<T> From<std::sync::PoisonError<T>> for Error {
    fn from(error: std::sync::PoisonError<T>) -> Self {
        Self::Generic(format!("poison error: {error}"))
    }
}

impl<T> From<crossbeam_channel::SendError<T>> for Error {
    fn from(error: crossbeam_channel::SendError<T>) -> Self {
        Self::Generic(format!("send error: {error}"))
    }
}

impl From<gix::discover::Error> for GixError {
    fn from(error: gix::discover::Error) -> Self {
        Self::Discover(Box::new(error))
    }
}

impl From<gix::discover::Error> for Error {
    fn from(error: gix::discover::Error) -> Self {
        Self::Gix(GixError::from(error))
    }
}

impl From<gix::pathspec::init::Error> for GixError {
    fn from(error: gix::pathspec::init::Error) -> Self {
        Self::PathspecInit(Box::new(error))
    }
}

impl From<gix::pathspec::init::Error> for Error {
    fn from(error: gix::pathspec::init::Error) -> Self {
        Self::Gix(GixError::from(error))
    }
}

impl From<gix::reference::head_tree_id::Error> for Error {
    fn from(error: gix::reference::head_tree_id::Error) -> Self {
        Self::Gix(GixError::from(error))
    }
}

impl From<gix::status::Error> for GixError {
    fn from(error: gix::status::Error) -> Self {
        Self::Status(Box::new(error))
    }
}

impl From<gix::status::Error> for Error {
    fn from(error: gix::status::Error) -> Self {
        Self::Gix(GixError::from(error))
    }
}

impl From<gix::status::into_iter::Error> for GixError {
    fn from(error: gix::status::into_iter::Error) -> Self {
        Self::StatusIntoIter(Box::new(error))
    }
}

impl From<gix::status::into_iter::Error> for Error {
    fn from(error: gix::status::into_iter::Error) -> Self {
        Self::Gix(GixError::from(error))
    }
}

impl From<gix::status::tree_index::Error> for GixError {
    fn from(error: gix::status::tree_index::Error) -> Self {
        Self::StatusTreeIndex(Box::new(error))
    }
}

impl From<gix::status::tree_index::Error> for Error {
    fn from(error: gix::status::tree_index::Error) -> Self {
        Self::Gix(GixError::from(error))
    }
}

impl From<gix::worktree::open_index::Error> for GixError {
    fn from(error: gix::worktree::open_index::Error) -> Self {
        Self::WorktreeOpenIndex(Box::new(error))
    }
}

impl From<gix::worktree::open_index::Error> for Error {
    fn from(error: gix::worktree::open_index::Error) -> Self {
        Self::Gix(GixError::from(error))
    }
}
