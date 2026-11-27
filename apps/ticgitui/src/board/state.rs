use std::collections::BTreeMap;

use ticgit_lib::{Ticket, TicketState};
use uuid::Uuid;

pub(crate) type AuthorNames = BTreeMap<String, String>;

pub(crate) struct Board {
    pub(crate) tickets: Vec<Ticket>,
    pub(crate) selected: Option<Uuid>,
    pub(crate) column: Column,
    pub(crate) backlog: bool,
    pub(crate) row: usize,
    pub(crate) filter: String,
    pub(crate) author_names: AuthorNames,
}

impl Board {
    pub(crate) fn new(author_names: AuthorNames) -> Self {
        Self {
            tickets: Vec::new(),
            selected: None,
            column: Column::Todo,
            backlog: false,
            row: 0,
            filter: String::new(),
            author_names,
        }
    }

    pub(crate) fn lane(&self) -> Lane {
        if self.backlog {
            Lane::Backlog
        } else {
            Lane::Column(self.column)
        }
    }

    pub(crate) fn ticket(&self, id: Uuid) -> Option<&Ticket> {
        self.tickets.iter().find(|ticket| ticket.id == id)
    }

    pub(crate) fn visible(&self, lane: Lane) -> impl Iterator<Item = &Ticket> {
        let needle = self.filter.to_lowercase();
        self.tickets.iter().filter(move |ticket| {
            Some(lane) == Lane::for_state(ticket.state) && matches_filter(ticket, &needle)
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lane {
    Column(Column),
    Backlog,
}

impl Lane {
    pub(crate) fn for_state(state: TicketState) -> Option<Self> {
        match state {
            TicketState::New => Some(Self::Backlog),
            TicketState::Assigned => Some(Self::Column(Column::Todo)),
            TicketState::InProgress | TicketState::Blocked | TicketState::Review => {
                Some(Self::Column(Column::InProgress))
            }
            TicketState::Resolved | TicketState::Wontfix | TicketState::Duplicate => {
                Some(Self::Column(Column::Done))
            }
            TicketState::Invalid => None,
        }
    }

    pub(crate) fn canonical_state(self) -> TicketState {
        match self {
            Self::Backlog => TicketState::New,
            Self::Column(Column::Todo) => TicketState::Assigned,
            Self::Column(Column::InProgress) => TicketState::InProgress,
            Self::Column(Column::Done) => TicketState::Resolved,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Column {
    Todo,
    InProgress,
    Done,
}

impl Column {
    pub(crate) const ALL: [Self; 3] = [Self::Todo, Self::InProgress, Self::Done];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Todo => "Todo",
            Self::InProgress => "In Progress",
            Self::Done => "Done",
        }
    }
}

fn matches_filter(ticket: &Ticket, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let tags = ticket
        .tags
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "{} {} {} {} {} {} {}",
        ticket.id,
        ticket.title,
        ticket.description.as_deref().unwrap_or_default(),
        ticket.assigned.as_deref().unwrap_or_default(),
        tags,
        ticket.status,
        ticket.state
    )
    .to_lowercase()
    .contains(needle)
}

#[cfg(test)]
mod tests {
    use super::{Column, Lane};
    use ticgit_lib::TicketState;

    #[test]
    fn ticket_states_map_to_lanes() {
        assert!(Lane::for_state(TicketState::New) == Some(Lane::Backlog));
        assert!(Lane::for_state(TicketState::Assigned) == Some(Lane::Column(Column::Todo)));
        assert!(Lane::for_state(TicketState::Blocked) == Some(Lane::Column(Column::InProgress)));
        assert!(Lane::for_state(TicketState::Invalid).is_none());
    }

    #[test]
    fn lanes_have_canonical_destination_states() {
        assert_eq!(
            Lane::Column(Column::Todo).canonical_state(),
            TicketState::Assigned
        );
        assert_eq!(
            Lane::Column(Column::InProgress).canonical_state(),
            TicketState::InProgress
        );
        assert_eq!(
            Lane::Column(Column::Done).canonical_state(),
            TicketState::Resolved
        );
    }
}
