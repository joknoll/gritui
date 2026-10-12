use ticgit_lib::{Ticket, TicketState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Todo,
    InProgress,
    Done,
}

impl Column {
    pub const ALL: [Self; 3] = [Self::Todo, Self::InProgress, Self::Done];

    pub fn title(self) -> &'static str {
        match self {
            Self::Todo => "Todo",
            Self::InProgress => "In Progress",
            Self::Done => "Done",
        }
    }

    pub fn canonical_state(self) -> TicketState {
        match self {
            Self::Todo => TicketState::Assigned,
            Self::InProgress => TicketState::InProgress,
            Self::Done => TicketState::Resolved,
        }
    }

    pub fn contains(self, state: TicketState) -> bool {
        match self {
            Self::Todo => state == TicketState::Assigned,
            Self::InProgress => matches!(
                state,
                TicketState::InProgress | TicketState::Blocked | TicketState::Review
            ),
            Self::Done => matches!(
                state,
                TicketState::Resolved | TicketState::Wontfix | TicketState::Duplicate
            ),
        }
    }

    pub fn of(state: TicketState) -> Option<Self> {
        Self::ALL.into_iter().find(|column| column.contains(state))
    }
}

pub fn matches_filter(ticket: &Ticket, filter: &str) -> bool {
    let needle = filter.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    let tags = ticket.tags.iter().cloned().collect::<Vec<_>>().join(" ");
    format!(
        "{} {} {} {} {} {} {}",
        ticket.id,
        ticket.title,
        ticket.description.as_deref().unwrap_or_default(),
        ticket.assigned.as_deref().unwrap_or_default(),
        tags,
        ticket.status,
        ticket.state,
    )
    .to_lowercase()
    .contains(&needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_state_maps_to_the_expected_column() {
        assert_eq!(Column::of(TicketState::New), None);
        assert_eq!(Column::of(TicketState::Assigned), Some(Column::Todo));
        assert_eq!(Column::of(TicketState::Blocked), Some(Column::InProgress));
        assert_eq!(Column::of(TicketState::Invalid), None);
    }

    #[test]
    fn columns_have_canonical_destination_states() {
        assert_eq!(Column::Todo.canonical_state(), TicketState::Assigned);
        assert_eq!(Column::InProgress.canonical_state(), TicketState::InProgress);
        assert_eq!(Column::Done.canonical_state(), TicketState::Resolved);
    }
}
