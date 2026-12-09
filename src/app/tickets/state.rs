use crate::repository::{Ticket, TicketSnapshot, TicketState, Users, WriteReceipt};

#[derive(Default)]
pub(in crate::app) enum Load {
    #[default]
    Idle,
    Loading,
    Uninitialized,
    Ready,
    Error(String),
}

#[derive(Clone, Copy)]
pub(in crate::app) enum Direction {
    Previous,
    Next,
}

impl Direction {
    fn step(self, current: usize, maximum: usize) -> usize {
        match self {
            Self::Previous => current.saturating_sub(1),
            Self::Next => current.saturating_add(1).min(maximum),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Lane {
    Column(Column),
    Backlog,
}

impl Lane {
    pub(in crate::app) const fn for_state(state: TicketState) -> Option<Self> {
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

    pub(in crate::app) const fn title(self) -> &'static str {
        match self {
            Self::Column(column) => column.title(),
            Self::Backlog => "Backlog",
        }
    }

    /// The state a ticket moved into this lane gets.
    pub(in crate::app::tickets) const fn canonical_state(self) -> TicketState {
        match self {
            Self::Backlog => TicketState::New,
            Self::Column(Column::Todo) => TicketState::Assigned,
            Self::Column(Column::InProgress) => TicketState::InProgress,
            Self::Column(Column::Done) => TicketState::Resolved,
        }
    }

    /// The lane `H` or `L` moves a card to: Backlog sits before Todo.
    const fn adjacent(self, direction: Direction) -> Self {
        match (self, direction) {
            (Self::Backlog | Self::Column(Column::Todo), Direction::Previous) => Self::Backlog,
            (Self::Backlog, Direction::Next) => Self::Column(Column::Todo),
            (Self::Column(column), _) => Self::Column(column.adjacent(direction)),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Column {
    #[default]
    Todo,
    InProgress,
    Done,
}

impl Column {
    pub(in crate::app) const ALL: [Self; 3] = [Self::Todo, Self::InProgress, Self::Done];

    pub(in crate::app::tickets) const fn title(self) -> &'static str {
        match self {
            Self::Todo => "Todo",
            Self::InProgress => "In Progress",
            Self::Done => "Done",
        }
    }

    const fn adjacent(self, direction: Direction) -> Self {
        match (self, direction) {
            (Self::Todo | Self::InProgress, Direction::Previous) => Self::Todo,
            (Self::Todo, Direction::Next) | (Self::Done, Direction::Previous) => Self::InProgress,
            (Self::InProgress | Self::Done, Direction::Next) => Self::Done,
        }
    }
}

/// A ticket change the worker has accepted and not yet answered.
pub(in crate::app) struct PendingWrite {
    pub(in crate::app) receipt: WriteReceipt,
    /// Shown when the change succeeds and the board alone does not show it.
    pub(in crate::app) done: Option<&'static str>,
    /// Open the written ticket in the editor once the board shows it.
    pub(in crate::app) then_edit: bool,
}

#[derive(Default)]
pub(in crate::app) struct Board {
    pub(in crate::app) load: Load,
    pub(in crate::app) row: usize,
    pub(in crate::app) detail_scroll: Option<usize>,
    /// Accepted changes in the order the worker runs them.
    pub(in crate::app) pending: Vec<PendingWrite>,
    /// A load is on its way from the repository worker.
    pub(in crate::app::tickets) loading: bool,
    /// The store changed after the load on its way was read, or while no load could be sent.
    pub(in crate::app::tickets) stale: bool,
    tickets: Vec<Ticket>,
    users: Users,
    source: Option<String>,
    writable: bool,
    column: Column,
    backlog: bool,
    filter: String,
}

impl Board {
    /// A load was sent. A board already shown stays on screen until the new one arrives.
    pub(in crate::app::tickets) fn start_load(&mut self) {
        self.loading = true;
        if !matches!(self.load, Load::Ready) {
            self.load = Load::Loading;
        }
    }

    pub(in crate::app) fn set_error(&mut self, message: String) {
        self.load = Load::Error(message);
    }

    pub(in crate::app) fn replace(&mut self, snapshot: TicketSnapshot) {
        let selected = self.selected().map(|ticket| ticket.id.clone());
        match snapshot {
            TicketSnapshot::Uninitialized => {
                self.load = Load::Uninitialized;
                self.source = None;
                self.writable = false;
                self.tickets.clear();
                self.users = Users::default();
            }
            TicketSnapshot::Loaded {
                source,
                writable,
                mut tickets,
                users,
            } => {
                tickets.sort_by_key(|ticket| (ticket.priority.is_none(), ticket.priority));
                self.load = Load::Ready;
                self.source = Some(source);
                self.writable = writable;
                self.tickets = tickets;
                self.users = users;
            }
        }
        if let Some(id) = &selected {
            self.show_lane_of(id);
        }
        self.reconcile_selection(selected.as_deref());
    }

    /// Replaces the tickets after a change and selects `id` in the lane it now belongs to.
    /// Details stay open when they showed that ticket.
    pub(in crate::app::tickets) fn replace_and_follow(
        &mut self,
        snapshot: TicketSnapshot,
        id: &str,
    ) {
        let detail = self
            .detail_scroll
            .filter(|_| self.selected().is_some_and(|ticket| ticket.id == id));
        self.replace(snapshot);
        if self.show_lane_of(id) {
            self.row = 0;
        }
        self.reconcile_selection(Some(id));
        if self.selected().is_some_and(|ticket| ticket.id == id) {
            self.detail_scroll = detail;
        }
    }

    /// Every ticket on the board, in any lane.
    pub(in crate::app) fn tickets(&self) -> &[Ticket] {
        &self.tickets
    }

    /// Names for the emails on these tickets.
    pub(in crate::app) const fn users(&self) -> &Users {
        &self.users
    }

    pub(in crate::app) fn source(&self) -> Option<&str> {
        self.source.as_deref()
    }

    /// The local `TicGit` store backs this board, so `ti` can change its tickets.
    pub(in crate::app) const fn writable(&self) -> bool {
        self.writable
    }

    /// The selected ticket and the state `H` or `L` gives it, unless it cannot move that way.
    pub(in crate::app::tickets) fn move_target(
        &self,
        direction: Direction,
    ) -> Option<(&Ticket, Lane)> {
        let ticket = self.selected()?;
        let lane = self.lane();
        let destination = lane.adjacent(direction);
        (destination != lane).then_some((ticket, destination))
    }

    pub(in crate::app) const fn lane(&self) -> Lane {
        if self.backlog {
            Lane::Backlog
        } else {
            Lane::Column(self.column)
        }
    }

    pub(in crate::app) fn visible(&self, lane: Lane) -> impl Iterator<Item = &Ticket> {
        let query = self.filter.to_lowercase();
        self.tickets.iter().filter(move |ticket| {
            Lane::for_state(ticket.state) == Some(lane)
                && matches_filter(ticket, &self.users, &query)
        })
    }

    pub(in crate::app) fn selected(&self) -> Option<&Ticket> {
        self.visible(self.lane()).nth(self.row)
    }

    pub(in crate::app::tickets) fn navigate_row(&mut self, direction: Direction) -> bool {
        let maximum = self.visible(self.lane()).count().saturating_sub(1);
        let next = direction.step(self.row, maximum);
        if next == self.row {
            return false;
        }
        self.row = next;
        self.detail_scroll = None;
        true
    }

    pub(in crate::app::tickets) fn navigate_column(&mut self, direction: Direction) -> bool {
        let column = self.column.adjacent(direction);
        if self.backlog || self.column == column {
            return false;
        }
        self.column = column;
        self.row = 0;
        self.detail_scroll = None;
        true
    }

    pub(in crate::app) const fn toggle_backlog(&mut self) -> bool {
        self.backlog = !self.backlog;
        self.row = 0;
        self.detail_scroll = None;
        true
    }

    pub(in crate::app) fn toggle_detail(&mut self) -> bool {
        if self.close_detail() {
            return true;
        }
        if self.selected().is_none() {
            return false;
        }
        self.detail_scroll = Some(0);
        true
    }

    pub(in crate::app::tickets) const fn close_detail(&mut self) -> bool {
        self.detail_scroll.take().is_some()
    }

    pub(in crate::app::tickets) fn scroll_detail(
        &mut self,
        direction: Direction,
        maximum: usize,
    ) -> bool {
        let Some(scroll) = &mut self.detail_scroll else {
            return false;
        };
        let next = direction.step((*scroll).min(maximum), maximum);
        if next == *scroll {
            return false;
        }
        *scroll = next;
        true
    }

    pub(in crate::app::tickets) fn set_filter(&mut self, query: String) -> bool {
        if query == self.filter {
            return false;
        }
        let selected = self.selected().map(|ticket| ticket.id.clone());
        self.filter = query;
        self.reconcile_selection(selected.as_deref());
        true
    }

    pub(in crate::app) const fn filter(&self) -> &str {
        self.filter.as_str()
    }

    /// Shows the lane that holds ticket `id`; reports whether that changed the lane.
    fn show_lane_of(&mut self, id: &str) -> bool {
        let Some(lane) = self
            .tickets
            .iter()
            .find(|ticket| ticket.id == id)
            .and_then(|ticket| Lane::for_state(ticket.state))
        else {
            return false;
        };
        let changed = lane != self.lane();
        self.backlog = lane == Lane::Backlog;
        if let Lane::Column(column) = lane {
            self.column = column;
        }
        changed
    }

    fn reconcile_selection(&mut self, selected: Option<&str>) {
        let restored =
            selected.and_then(|id| self.visible(self.lane()).position(|ticket| ticket.id == id));
        self.row = restored.unwrap_or_else(|| {
            self.row
                .min(self.visible(self.lane()).count().saturating_sub(1))
        });
        if restored.is_none() {
            self.detail_scroll = None;
        }
    }
}

fn matches_filter(ticket: &Ticket, users: &Users, query: &str) -> bool {
    query.is_empty()
        || [
            Some(ticket.id.as_str()),
            Some(ticket.title.as_str()),
            ticket.description.as_deref(),
            ticket.assigned.as_deref(),
            ticket.assigned.as_deref().map(|email| users.name(email)),
            ticket.milestone.as_deref(),
            Some(ticket.state.as_str()),
        ]
        .into_iter()
        .flatten()
        .chain(ticket.tags.iter().map(String::as_str))
        .any(|value| value.to_lowercase().contains(query))
}

#[cfg(test)]
mod tests {
    use super::{Board, Column, Direction, Lane, Ticket, TicketSnapshot, TicketState, Users};

    #[test]
    fn refresh_follows_the_selected_ticket_into_its_new_lane() {
        let mut board = Board::default();
        board.replace(snapshot(vec![
            ticket("alpha", TicketState::Assigned),
            ticket("beta", TicketState::Assigned),
        ]));
        assert!(board.navigate_row(Direction::Next));
        assert!(board.toggle_detail());
        assert!(board.scroll_detail(Direction::Next, 1));

        board.replace(snapshot(vec![
            ticket("alpha", TicketState::Assigned),
            ticket("other", TicketState::Blocked),
            ticket("beta", TicketState::Review),
        ]));
        assert_eq!(board.lane(), Lane::Column(Column::InProgress));
        assert_eq!(selected(&board), Some("beta"));
        assert_eq!(board.detail_scroll, Some(1));
    }

    #[test]
    fn filtering_out_the_selected_ticket_closes_its_details() {
        let mut board = Board::default();
        board.replace(snapshot(vec![
            ticket("other", TicketState::Blocked),
            ticket("beta", TicketState::Review),
        ]));
        assert!(board.navigate_column(Direction::Next));
        assert!(board.navigate_row(Direction::Next));
        assert!(board.toggle_detail());

        assert!(board.set_filter("REVIEW".to_owned()));
        assert_eq!(selected(&board), Some("beta"));
        assert_eq!(board.detail_scroll, Some(0));

        assert!(board.set_filter("other".to_owned()));
        assert_eq!(selected(&board), Some("other"));
        assert_eq!(board.detail_scroll, None);
    }

    fn selected(board: &Board) -> Option<&str> {
        board.selected().map(|ticket| ticket.id.as_str())
    }

    fn snapshot(tickets: Vec<Ticket>) -> TicketSnapshot {
        TicketSnapshot::Loaded {
            source: "git-meta.sqlite".to_owned(),
            writable: true,
            tickets,
            users: Users::default(),
        }
    }

    fn ticket(id: &str, state: TicketState) -> Ticket {
        Ticket {
            id: id.to_owned(),
            title: id.to_owned(),
            state,
            ..Ticket::default()
        }
    }
}
