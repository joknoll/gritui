use super::Notice;
use crate::app::operations::Confirmation;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum View {
    #[default]
    #[serde(alias = "worktrees")]
    Status,
    History,
    Files,
    Tickets,
}

impl View {
    pub(in crate::app) const ALL: [Self; 4] =
        [Self::Status, Self::History, Self::Files, Self::Tickets];

    pub(in crate::app) const fn title(self) -> &'static str {
        match self {
            Self::Status => "Status",
            Self::History => "History",
            Self::Files => "Files",
            Self::Tickets => "Tickets",
        }
    }

    pub(in crate::app) const fn number(self) -> char {
        match self {
            Self::Status => '1',
            Self::History => '2',
            Self::Files => '3',
            Self::Tickets => '4',
        }
    }
}

/// Window-level state shared by every view: the status line, the help overlay and key chords.
#[derive(Default)]
pub(in crate::app) struct ChromeState {
    pub(super) notice: Option<Notice>,
    pub(in crate::app) deferred_confirmations: VecDeque<Confirmation>,
    pending_g: bool,
}

impl ChromeState {
    /// Arms the `g` prefix: the next key may complete a `gg` chord.
    pub(in crate::app) const fn await_g(&mut self) {
        self.pending_g = true;
    }

    /// Disarms the `g` prefix and reports whether it was armed. Every key does this once.
    pub(in crate::app) const fn take_g(&mut self) -> bool {
        std::mem::replace(&mut self.pending_g, false)
    }
}

pub(in crate::app) enum Pager {
    Help(u16),
    OperationLog(u16),
}

/// A yes/no question.
pub(in crate::app) enum Confirm {
    Repository(Confirmation),
    Quit,
}
