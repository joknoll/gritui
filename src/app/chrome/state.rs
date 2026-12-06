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
}

impl View {
    pub(in crate::app) const ALL: [Self; 3] = [Self::Status, Self::History, Self::Files];

    pub(super) const fn title(self) -> &'static str {
        match self {
            Self::Status => "Status",
            Self::History => "History",
            Self::Files => "Files",
        }
    }

    pub(in crate::app) const fn number(self) -> char {
        match self {
            Self::Status => '1',
            Self::History => '2',
            Self::Files => '3',
        }
    }
}

/// Window-level state shared by every view: the status line, the help overlay and key chords.
#[derive(Default)]
pub(in crate::app) struct ChromeState {
    pub(in crate::app) message: Option<String>,
    pub(in crate::app) pager: Option<Pager>,
    pub(in crate::app) prompt: Option<Prompt>,
    pub(in crate::app) deferred_confirmations: VecDeque<Confirmation>,
    pub(in crate::app) pending_g: bool,
}

pub(in crate::app) enum Pager {
    Help(u16),
    OperationLog(u16),
}

pub(in crate::app) enum Prompt {
    Repository(Confirmation),
    Quit,
}
