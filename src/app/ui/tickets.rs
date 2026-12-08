use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use super::{
    RenderState,
    notes::card::comment_card,
    style::Palette,
    widgets::{self, Pane},
};
use crate::{
    app::{
        App,
        tickets::{Board, Column, Lane, Load, TicketPrompt},
    },
    repository::{Ticket, TicketState},
};

impl App {
    pub(in crate::app) fn draw_tickets(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut RenderState,
        palette: &Palette,
    ) {
        let board = &self.tickets;
        match &board.load {
            Load::Idle | Load::Loading => {
                notice(frame, area, palette, "Loading tickets…", None);
                return;
            }
            Load::Uninitialized => {
                notice(
                    frame,
                    area,
                    palette,
                    "No TicGit metadata",
                    Some("Press I to run ti init, or fetch a shared metadata ref and press R."),
                );
                return;
            }
            Load::Error(message) => {
                notice(
                    frame,
                    area,
                    palette,
                    "Could not load tickets",
                    Some(message),
                );
                return;
            }
            Load::Ready => {}
        }

        if let Some((ticket, scroll)) = board.selected().zip(board.detail_scroll) {
            render.measurements.ticket_detail_max_scroll =
                Some(draw_detail(frame, area, palette, board, ticket, scroll));
            return;
        }

        let area = draw_context(frame, area, palette, board);
        if board.lane() == Lane::Backlog || area.width < 76 {
            draw_lane(frame, area, palette, board, board.lane());
            return;
        }

        let [left, remaining] = widgets::columns(
            palette,
            frame,
            area,
            [Constraint::Ratio(1, 3), Constraint::Min(1)],
        );
        let [middle, right] = widgets::columns(
            palette,
            frame,
            remaining,
            [Constraint::Ratio(1, 2), Constraint::Min(1)],
        );
        for (column, pane) in Column::ALL.into_iter().zip([left, middle, right]) {
            draw_lane(frame, pane, palette, board, Lane::Column(column));
        }
    }
}

pub(super) fn prompt_title(purpose: &TicketPrompt) -> String {
    match purpose {
        TicketPrompt::Filter => "Filter tickets".to_owned(),
        TicketPrompt::Comment { title, .. } => format!("Comment on {title}"),
        TicketPrompt::New => "New ticket".to_owned(),
        TicketPrompt::Priority { title, .. } => {
            format!("Priority for {title} (lower is more important, empty clears)")
        }
        TicketPrompt::Tags { title, .. } => format!("Tags for {title}"),
        TicketPrompt::StartWork { title, .. } => {
            format!("Start work on {title}: branch from HEAD")
        }
    }
}

/// Every `TicGit` lifecycle state with the lane it shows in; the current one is marked.
pub(super) fn draw_lifecycle_picker(
    frame: &mut Frame,
    area: Rect,
    (title, current, selected): (&str, TicketState, usize),
    palette: &Palette,
) {
    let mut body = vec![Line::raw("")];
    body.extend(TicketState::ALL.iter().enumerate().map(|(index, &state)| {
        let lane = Lane::for_state(state).map_or("hidden from the board", Lane::title);
        let note = if state == current {
            format!("{lane} · current")
        } else {
            lane.to_owned()
        };
        widgets::choice(
            palette,
            index,
            &format!("{:<13}", state.as_str()),
            &note,
            index == selected,
        )
    }));
    let title = widgets::fit(title, widgets::sheet_width(area).saturating_sub(7));
    widgets::sheet(
        palette,
        frame,
        area,
        widgets::heading(palette, "State", &title),
        body,
    );
}

fn notice(frame: &mut Frame, area: Rect, palette: &Palette, title: &str, body: Option<&str>) {
    let area = Pane::new(palette, title, false).render(frame, area);
    if let Some(body) = body {
        let width = usize::from(area.width).saturating_sub(2);
        let lines = widgets::wrap(body, width)
            .into_iter()
            .map(|line| widgets::empty_row(palette, &line))
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines), area);
    }
}

fn draw_context(frame: &mut Frame, area: Rect, palette: &Palette, board: &Board) -> Rect {
    if area.height < 4 {
        return area;
    }
    let [context, body] = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(area);
    let width = usize::from(context.width);
    let filter = board.filter();
    let backlog = (board.lane() != Lane::Backlog)
        .then(|| board.visible(Lane::Backlog).count())
        .filter(|&count| count > 0);
    let mut spans = Vec::new();
    if let Some(current) = board.current() {
        let title = widgets::fit(&current.title, width / 3);
        spans.push(Span::styled("  ▸ ", palette.accent()));
        spans.push(Span::raw(title));
    }
    if let Some(count) = backlog {
        spans.push(Span::raw("  "));
        spans.push(Span::styled("b", palette.accent()));
        spans.push(Span::styled(format!(" Backlog {count}"), palette.muted()));
    }
    if !filter.is_empty() {
        let used = spans.iter().map(Span::width).sum::<usize>();
        let query = widgets::fit(filter, width.saturating_sub(used).saturating_sub(4));
        spans.push(Span::styled(format!("  /{query}"), palette.accent()));
    }
    // Whether keys can change these tickets matters more than where they were read from.
    let (source, style) = if board.writable() {
        let users = board.users();
        users.me().map_or_else(
            || {
                (
                    "local · user.email not set".to_owned(),
                    Style::default().fg(palette.attention),
                )
            },
            |me| {
                (
                    format!("local · editable · as {}", users.name(me)),
                    palette.muted(),
                )
            },
        )
    } else {
        (
            format!("read-only · {}", board.source().unwrap_or("snapshot")),
            Style::default().fg(palette.attention),
        )
    };
    let used = spans.iter().map(Span::width).sum::<usize>();
    let room = width.saturating_sub(used).saturating_sub(2);
    let source = widgets::fit(&source, room);
    if width >= 54 && !source.is_empty() {
        let gap = room.saturating_sub(source.width());
        spans.push(Span::raw(" ".repeat(gap.saturating_add(1))));
        spans.push(Span::styled(source, style));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), context);
    body
}

/// Rows between two cards in a lane.
const CARD_GAP: usize = 1;
/// Card titles wrap to at most this many rows.
const TITLE_ROWS: usize = 2;

fn draw_lane(frame: &mut Frame, area: Rect, palette: &Palette, board: &Board, lane: Lane) {
    let active = board.lane() == lane;
    let tickets = board.visible(lane).collect::<Vec<_>>();
    let body = Pane::new(palette, lane.title(), active)
        .detail(tickets.len().to_string())
        .render(frame, area);
    if body.is_empty() {
        return;
    }
    if tickets.is_empty() {
        let message = if board.filter().is_empty() {
            "No tickets"
        } else {
            "No matching tickets"
        };
        frame.render_widget(Paragraph::new(widgets::empty_row(palette, message)), body);
        return;
    }

    let height = usize::from(body.height);
    let width = usize::from(body.width);
    let selected = active.then_some(board.row);
    if lane == Lane::Backlog || body.height < 6 || body.width < 20 {
        let first = selected.map_or(0, |row| widgets::viewport_start(row, tickets.len(), height));
        let lines = tickets
            .iter()
            .enumerate()
            .skip(first)
            .take(height)
            .map(|(index, ticket)| {
                compact_row(palette, board, ticket, width, selected == Some(index))
            })
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines), body);
        return;
    }

    let cards = tickets
        .iter()
        .enumerate()
        .map(|(index, ticket)| card_lines(palette, board, ticket, width, selected == Some(index)))
        .collect::<Vec<_>>();
    let heights = cards.iter().map(Vec::len).collect::<Vec<_>>();
    let mut y = body.top();
    for (index, lines) in cards
        .into_iter()
        .enumerate()
        .skip(first_card(&heights, selected, height))
    {
        let Ok(rows) = u16::try_from(lines.len()) else {
            break;
        };
        if y.saturating_add(rows) > body.bottom() {
            break;
        }
        let card = Rect {
            y,
            height: rows,
            ..body
        };
        if selected != Some(index) {
            frame.render_widget(Block::default().style(palette.surface()), card);
        }
        frame.render_widget(Paragraph::new(lines), card);
        y = y.saturating_add(rows).saturating_add(1);
    }
}

/// The first card to draw so the cards from it through the selected one fit in `height`,
/// scrolling no further than needed.
fn first_card(heights: &[usize], selected: Option<usize>, height: usize) -> usize {
    let Some(selected) = selected else {
        return 0;
    };
    let span = |first: usize| {
        heights
            .iter()
            .take(selected.saturating_add(1))
            .skip(first)
            .map(|rows| rows.saturating_add(CARD_GAP))
            .sum::<usize>()
            .saturating_sub(CARD_GAP)
    };
    (0..selected)
        .find(|&first| span(first) <= height)
        .unwrap_or(selected)
}

/// A card: the title on up to two rows, then the state and who owns the ticket.
fn card_lines(
    palette: &Palette,
    board: &Board,
    ticket: &Ticket,
    width: usize,
    selected: bool,
) -> Vec<Line<'static>> {
    // The gutter on the left and one column of padding on the right.
    let text = width.saturating_sub(3).max(1);
    let title_style = if closed(ticket.state) {
        palette.muted()
    } else {
        Style::default()
    }
    .add_modifier(Modifier::BOLD);
    let mut lines = clamp_wrap(&ticket.title, text, TITLE_ROWS)
        .into_iter()
        .map(|line| {
            widgets::list_row(
                palette,
                vec![Span::styled(line, title_style)],
                width,
                selected,
            )
        })
        .collect::<Vec<_>>();
    lines.push(widgets::list_row(
        palette,
        ticket_metadata(palette, board, ticket, text, true),
        width,
        selected,
    ));
    lines
}

/// `text` wrapped to `width`, with the last of `rows` rows ending in `…` when it is longer.
fn clamp_wrap(text: &str, width: usize, rows: usize) -> Vec<String> {
    let mut lines = widgets::wrap(text, width);
    if lines.len() > rows {
        let rest = lines.split_off(rows.saturating_sub(1)).join(" ");
        lines.push(
            widgets::fit(&rest, width.saturating_sub(1))
                .trim_end_matches('…')
                .to_owned()
                + "…",
        );
    }
    lines
}

fn compact_row(
    palette: &Palette,
    board: &Board,
    ticket: &Ticket,
    width: usize,
    selected: bool,
) -> Line<'static> {
    let room = width.saturating_sub(3);
    let metadata = ticket_metadata(palette, board, ticket, room / 2, room >= 60);
    let metadata_width = metadata.iter().map(Span::width).sum::<usize>();
    let title_room = room.saturating_sub(metadata_width.saturating_add(2));
    let title = widgets::fit(&ticket.title, title_room);
    let gap = title_room.saturating_sub(title.width()).saturating_add(2);
    let mut spans = vec![Span::raw(title), Span::raw(" ".repeat(gap))];
    spans.extend(metadata);
    widgets::list_row(palette, spans, width, selected)
}

/// A `●` on the current ticket, the exact `TicGit` state in its colour, then priority, milestone,
/// owner and, with `tags`, the points and tags, fitted to `width`.
fn ticket_metadata(
    palette: &Palette,
    board: &Board,
    ticket: &Ticket,
    width: usize,
    tags: bool,
) -> Vec<Span<'static>> {
    let users = board.users();
    let current = board
        .current()
        .is_some_and(|current| current.id == ticket.id);
    let marker = if current { "● " } else { "" };
    let width = width.saturating_sub(marker.width());
    let state = widgets::fit(ticket.state.as_str(), width);
    let mut parts = vec![state.clone()];
    parts.extend(ticket.priority.map(|priority| format!("P{priority}")));
    parts.extend(
        ticket
            .milestone
            .as_ref()
            .map(|milestone| format!("◆{milestone}")),
    );
    if tags {
        parts.extend(ticket.points.map(|points| format!("{points}pt")));
    }
    parts.extend(
        ticket
            .assigned
            .as_deref()
            .map(|owner| users.short(owner).to_owned()),
    );
    if tags && !ticket.tags.is_empty() {
        parts.push(tag_list(&ticket.tags));
    }
    let rest = parts.join(" · ");
    let rest = widgets::fit(
        rest.get(state.len()..).unwrap_or_default(),
        width.saturating_sub(state.width()),
    );
    vec![
        Span::styled(marker, palette.accent()),
        Span::styled(state, state_style(palette, ticket.state)),
        Span::styled(rest, palette.muted()),
    ]
}

fn tag_list(tags: &[String]) -> String {
    tags.iter()
        .map(|tag| format!("#{tag}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn draw_detail(
    frame: &mut Frame,
    area: Rect,
    palette: &Palette,
    board: &Board,
    ticket: &Ticket,
    scroll: usize,
) -> usize {
    let users = board.users();
    let body = Pane::new(palette, board.lane().title(), true)
        .detail(short_id(&ticket.id))
        .render(frame, area);
    let width = usize::from(body.width);
    let text = width.saturating_sub(3).max(1);
    let mut lines = Vec::new();
    push_wrapped(
        &mut lines,
        &ticket.title,
        text,
        Style::default().add_modifier(Modifier::BOLD),
    );
    let mut meta = vec![
        Span::raw("  "),
        Span::styled(ticket.state.as_str(), state_style(palette, ticket.state)),
    ];
    if let Some(priority) = ticket.priority {
        meta.push(Span::styled(format!(" · P{priority}"), palette.muted()));
    }
    if let Some(milestone) = &ticket.milestone {
        meta.push(Span::styled(format!(" · ◆{milestone}"), palette.muted()));
    }
    if let Some(points) = ticket.points {
        meta.push(Span::styled(format!(" · {points}pt"), palette.muted()));
    }
    if board
        .current()
        .is_some_and(|current| current.id == ticket.id)
    {
        meta.push(Span::styled(" · current", palette.accent()));
    }
    meta.push(Span::styled(
        format!(
            " · {}",
            ticket
                .assigned
                .as_deref()
                .map_or("unassigned", |owner| users.name(owner))
        ),
        palette.muted(),
    ));
    lines.push(Line::from(meta));
    if !ticket.tags.is_empty() {
        push_wrapped(&mut lines, &tag_list(&ticket.tags), text, palette.accent());
    }
    let opened = ticket.created_by.as_deref().map_or_else(
        || ticket.id.clone(),
        |author| format!("{} · opened by {}", ticket.id, users.name(author)),
    );
    push_wrapped(&mut lines, &opened, text, palette.faint());

    lines.push(Line::default());
    match ticket
        .description
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        Some(description) => push_wrapped(&mut lines, description, text, Style::default()),
        None => push_wrapped(
            &mut lines,
            "No description · e to edit",
            text,
            palette.muted().add_modifier(Modifier::ITALIC),
        ),
    }

    lines.push(Line::default());
    let count = ticket.comments.len();
    lines.push(Line::from(vec![
        Span::raw("  "),
        Span::styled("Comments", Style::default().add_modifier(Modifier::BOLD)),
        Span::styled(format!(" {count}"), palette.muted()),
    ]));
    if count == 0 {
        push_wrapped(&mut lines, "c to add one", text, palette.muted());
    }
    for comment in &ticket.comments {
        lines.push(Line::default());
        lines.extend(comment_card(
            Line::styled(users.name(&comment.author).to_owned(), palette.muted()),
            &comment.body,
            width,
            palette,
        ));
    }

    let height = usize::from(body.height);
    let maximum = lines.len().saturating_sub(height);
    let visible = lines
        .into_iter()
        .skip(scroll.min(maximum))
        .take(height)
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(visible), body);
    maximum
}

fn push_wrapped(lines: &mut Vec<Line<'static>>, text: &str, width: usize, style: Style) {
    lines.extend(
        widgets::wrap(text, width)
            .into_iter()
            .map(|line| Line::from(vec![Span::raw("  "), Span::styled(line, style)])),
    );
}

fn short_id(id: &str) -> &str {
    id.char_indices()
        .nth(8)
        .and_then(|(index, _)| id.get(..index))
        .unwrap_or(id)
}

const fn closed(state: TicketState) -> bool {
    matches!(
        state,
        TicketState::Resolved
            | TicketState::Wontfix
            | TicketState::Duplicate
            | TicketState::Invalid
    )
}

fn state_style(palette: &Palette, state: TicketState) -> Style {
    match state {
        TicketState::New | TicketState::Assigned | TicketState::Invalid => palette.muted(),
        TicketState::InProgress | TicketState::Review => palette.accent(),
        TicketState::Blocked => Style::default().fg(palette.attention),
        TicketState::Resolved | TicketState::Wontfix | TicketState::Duplicate => {
            Style::default().fg(palette.added)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use ratatui::{Terminal, backend::TestBackend, buffer::Cell};

    use super::*;
    use crate::{
        app::{View, tests::unopened_settings},
        repository::{TicketComment, TicketSnapshot, Users},
    };

    #[test]
    fn narrow_board_keeps_the_focused_lane_and_backlog_visible() {
        let mut app = App::new(unopened_settings(), View::Tickets, Instant::now());
        let tickets = [
            ("000001", "Plan it", TicketState::New),
            ("000002", "Start it", TicketState::Assigned),
            ("000003", "Try it", TicketState::Review),
            ("000004", "Ship it", TicketState::Resolved),
        ]
        .into_iter()
        .map(|(id, title, state)| Ticket {
            id: id.into(),
            title: title.into(),
            state,
            description: None,
            assigned: None,
            priority: None,
            tags: Vec::new(),
            comments: vec![TicketComment {
                author: "dev@example.com".into(),
                body: "Ready for review".into(),
            }],
            ..Ticket::default()
        })
        .collect();
        app.tickets.replace(TicketSnapshot::Loaded {
            source: "refs/meta/local/main".into(),
            writable: false,
            tickets,
            users: Users::default(),
            current: None,
        });
        let wide = screen(&app, 90);
        assert!(wide.contains("b Backlog 1"));
        assert!(wide.contains("Start it"));
        assert!(wide.contains("Try it"));
        assert!(wide.contains("Ship it"));
        let narrow = screen(&app, 24);
        assert!(narrow.contains("b Backlog 1"));
        assert!(narrow.contains("Start it"));
        assert!(!narrow.contains("Try it"));
        assert!(app.tickets.toggle_detail());
        let detail = screen(&app, 24);
        assert!(detail.contains("dev@example.com"));
        assert!(detail.contains("Ready for review"));
        app.tickets.toggle_backlog();
        let backlog = screen(&app, 24);
        assert!(backlog.contains("Plan it"));
        assert!(!backlog.contains("Start it"));
    }

    #[test]
    fn the_board_marks_the_current_ticket_and_details_show_its_fields() {
        let mut app = App::new(unopened_settings(), View::Tickets, Instant::now());
        app.tickets.replace(TicketSnapshot::Loaded {
            source: "git-meta.sqlite".into(),
            writable: true,
            tickets: vec![Ticket {
                id: "000001".into(),
                title: "Plan it".into(),
                state: TicketState::Assigned,
                milestone: Some("v1".into()),
                points: Some(3),
                created_by: Some("ann@example.com".into()),
                ..Ticket::default()
            }],
            users: Users::for_test(&[("ann", "ann@example.com")], None),
            current: Some("000001".into()),
        });
        let board = screen(&app, 70);
        assert!(board.contains("◆v1"), "cards show the milestone");
        assert!(
            board.contains("▸ Plan it"),
            "the context names the current ticket"
        );
        assert!(board.contains("● assigned"), "{board}");
        assert!(app.tickets.toggle_detail());
        let detail = screen(&app, 70);
        assert!(detail.contains("◆v1 · 3pt"), "{detail}");
        assert!(detail.contains("opened by ann"), "{detail}");
        assert!(detail.contains("· current"), "{detail}");
    }

    fn screen(app: &App, width: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, 14)).unwrap();
        let mut render = RenderState::default();
        let palette = Palette::for_test();
        terminal
            .draw(|frame| app.draw_tickets(frame, frame.area(), &mut render, &palette))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(Cell::symbol)
            .collect()
    }
}
