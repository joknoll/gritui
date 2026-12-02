use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum View {
    #[default]
    #[serde(alias = "worktrees")]
    Status,
    History,
    Files,
}

impl View {
    pub(super) const ALL: [Self; 3] = [Self::Status, Self::History, Self::Files];

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Status => "Status",
            Self::History => "History",
            Self::Files => "Files",
        }
    }

    pub(super) fn number(self) -> char {
        match self {
            Self::Status => '1',
            Self::History => '2',
            Self::Files => '3',
        }
    }
}
