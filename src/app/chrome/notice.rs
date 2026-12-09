//! One-line notice above footer: what just happened, what is in progress, or what failed.
use rootcause::Report;

use super::ChromeState;
use crate::report::error_summary;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Tone {
    Info,
    /// Work user started and is waiting for, such as saving ticket.
    Progress,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Notice {
    pub(in crate::app) text: String,
    pub(in crate::app) tone: Tone,
}

impl Notice {
    pub(in crate::app) fn progress(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: Tone::Progress,
        }
    }

    pub(in crate::app) fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: Tone::Error,
        }
    }

    /// Failure as its one-line summary.
    pub(in crate::app) fn report<C: ?Sized>(error: &Report<C>) -> Self {
        Self::error(error_summary(error))
    }
}

impl From<&str> for Notice {
    fn from(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            tone: Tone::Info,
        }
    }
}

impl From<String> for Notice {
    fn from(text: String) -> Self {
        Self {
            text,
            tone: Tone::Info,
        }
    }
}

/// Latest notice replaces one before; next key dismisses it.
impl ChromeState {
    pub(in crate::app) fn notify(&mut self, notice: impl Into<Notice>) {
        self.notice = Some(notice.into());
    }

    pub(in crate::app) const fn notice(&self) -> Option<&Notice> {
        self.notice.as_ref()
    }

    pub(in crate::app) fn message(&self) -> Option<&str> {
        self.notice.as_ref().map(|notice| notice.text.as_str())
    }

    pub(in crate::app) fn clear_notice(&mut self) {
        self.notice = None;
    }

    /// Clears notice only while it still shows `text`, so newer one stays.
    pub(in crate::app) fn clear_notice_if(&mut self, text: &str) {
        if self.message() == Some(text) {
            self.notice = None;
        }
    }

    /// Clears notice user has seen; reports whether there was one.
    pub(in crate::app) fn dismiss_notice(&mut self) -> bool {
        self.notice.take().is_some()
    }
}
