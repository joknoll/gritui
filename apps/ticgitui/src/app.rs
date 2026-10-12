use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::Command;

use anyhow::Context;
use crossterm::{
    event::{DisableMouseCapture, EnableMouseCapture, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
    Frame,
};
use ticgit_lib::{Ticket, TicketState};
use uuid::Uuid;

use crate::model::{matches_filter, Column};
use crate::store::{Repository, TicketDraft};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Board,
    Detail,
    Form,
    Comment,
    Filter,
    Help,
    ArchiveConfirm,
}

pub struct App {
    repo: Repository,
    cwd: PathBuf,
    tickets: Vec<Ticket>,
    selected: Option<Uuid>,
    column: usize,
    row: usize,
    screen: Screen,
    backlog: bool,
    draft: TicketDraft,
    input: String,
    filter: String,
    message: Option<String>,
    author_names: BTreeMap<String, String>,
    pub quit: bool,
    terminal_reset: bool,
    card_hits: Vec<(Rect, Uuid)>,
}

impl App {
    pub fn new(repo: Repository, cwd: PathBuf) -> Self {
        let author_names = repo.author_names();
        let default_author = repo.default_author().unwrap_or_default().to_owned();
        let mut app = Self {
            repo,
            cwd,
            tickets: Vec::new(),
            selected: None,
            column: 0,
            row: 0,
            screen: Screen::Board,
            backlog: false,
            draft: empty_draft(default_author),
            input: String::new(),
            filter: String::new(),
            message: None,
            author_names,
            quit: false,
            terminal_reset: false,
            card_hits: Vec::new(),
        };
        app.reload();
        app
    }

    fn reload(&mut self) {
        let keep = self.selected;
        match self.repo.list() {
            Ok(mut tickets) => {
                tickets.sort_by_key(|ticket| (Column::of(ticket.state).map(|column| column as u8), ticket.priority, ticket.created_at));
                self.tickets = tickets;
                self.selected = keep.filter(|id| self.tickets.iter().any(|ticket| ticket.id == *id));
                self.ensure_selection();
                self.message = None;
            }
            Err(error) => self.message = Some(error.to_string()),
        }
    }

    fn visible_in(&self, column: Column) -> Vec<&Ticket> {
        self.tickets
            .iter()
            .filter(|ticket| column.contains(ticket.state) && matches_filter(ticket, &self.filter))
            .collect()
    }

    fn visible_backlog(&self) -> Vec<&Ticket> {
        self.tickets
            .iter()
            .filter(|ticket| ticket.state == TicketState::New && matches_filter(ticket, &self.filter))
            .collect()
    }

    fn selected_ticket(&self) -> Option<&Ticket> {
        let id = self.selected?;
        self.tickets.iter().find(|ticket| ticket.id == id)
    }

    fn ensure_selection(&mut self) {
        let ids: Vec<_> = if self.backlog {
            self.visible_backlog().iter().map(|ticket| ticket.id).collect()
        } else {
            self.visible_in(Column::ALL[self.column]).iter().map(|ticket| ticket.id).collect()
        };
        if ids.is_empty() {
            self.selected = None;
            self.row = 0;
        } else {
            self.row = self.row.min(ids.len() - 1);
            self.selected = Some(ids[self.row]);
        }
    }

    fn move_vertical(&mut self, delta: isize) {
        let len = if self.backlog {
            self.visible_backlog().len()
        } else {
            self.visible_in(Column::ALL[self.column]).len()
        };
        if len == 0 {
            return;
        }
        self.row = (self.row as isize + delta).clamp(0, len as isize - 1) as usize;
        self.ensure_selection();
    }

    fn move_horizontal(&mut self, delta: isize) {
        if self.backlog {
            return;
        }
        self.column = (self.column as isize + delta).clamp(0, 2) as usize;
        self.row = 0;
        self.ensure_selection();
    }

    fn move_ticket(&mut self, delta: isize) {
        let Some(id) = self.selected else { return };
        let (state, destination, backlog) = if self.backlog {
            if delta < 1 {
                return;
            }
            (TicketState::Assigned, 0, false)
        } else if self.column == 0 && delta < 0 {
            (TicketState::New, 0, true)
        } else {
            let destination = (self.column as isize + delta).clamp(0, 2) as usize;
            if destination == self.column {
                return;
            }
            (Column::ALL[destination].canonical_state(), destination, false)
        };
        match self.repo.move_to(id, state) {
            Ok(()) => {
                self.backlog = backlog;
                self.column = destination;
                self.row = 0;
                self.reload();
                self.selected = Some(id);
                self.row = if self.backlog {
                    self.visible_backlog().iter().position(|ticket| ticket.id == id).unwrap_or(0)
                } else {
                    self.visible_in(Column::ALL[self.column]).iter().position(|ticket| ticket.id == id).unwrap_or(0)
                };
            }
            Err(error) => self.message = Some(error.to_string()),
        }
    }

    pub fn key(&mut self, key: KeyEvent) {
        if self.screen == Screen::Form {
            self.form_key(key);
            return;
        }
        if matches!(self.screen, Screen::Comment | Screen::Filter) {
            self.input_key(key);
            return;
        }
        if self.screen == Screen::ArchiveConfirm {
            match key.code {
                KeyCode::Char('y') => {
                    if let Some(id) = self.selected {
                        match self.repo.move_to(id, TicketState::Invalid) {
                            Ok(()) => { self.reload(); self.screen = Screen::Board; }
                            Err(error) => self.message = Some(error.to_string()),
                        }
                    }
                }
                KeyCode::Char('n') | KeyCode::Esc => self.screen = Screen::Board,
                _ => {}
            }
            return;
        }
        if self.screen != Screen::Board {
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => self.screen = Screen::Board,
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Down | KeyCode::Char('j') => self.move_vertical(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_vertical(-1),
            KeyCode::Right | KeyCode::Char('l') => self.move_horizontal(1),
            KeyCode::Left | KeyCode::Char('h') => self.move_horizontal(-1),
            KeyCode::Char('L') => self.move_ticket(1),
            KeyCode::Char('H') => self.move_ticket(-1),
            KeyCode::Char('d') if !self.backlog && self.column == 0 && self.selected.is_some() => {
                let id = self.selected.expect("guarded by selected check");
                match self.repo.move_to(id, TicketState::Invalid) {
                    Ok(()) => self.reload(),
                    Err(error) => self.message = Some(error.to_string()),
                }
            }
            KeyCode::Enter | KeyCode::Char('d') if self.selected.is_some() => self.screen = Screen::Detail,
            KeyCode::Char('a') => {
                self.draft = empty_draft(self.repo.default_author().unwrap_or_default().to_owned());
                self.screen = Screen::Form;
            }
            KeyCode::Char('e') => self.edit_in_editor(),
            KeyCode::Char('c') if self.selected.is_some() => {
                self.input.clear();
                self.screen = Screen::Comment;
            }
            KeyCode::Char('/') => {
                self.input = self.filter.clone();
                self.screen = Screen::Filter;
            }
            KeyCode::Char('r') => self.reload(),
            KeyCode::Char('b') => {
                self.backlog = !self.backlog;
                self.row = 0;
                self.ensure_selection();
            }
            KeyCode::Char('x') if self.selected.is_some() => self.screen = Screen::ArchiveConfirm,
            KeyCode::Char('?') => self.screen = Screen::Help,
            _ => {}
        }
    }

    fn input_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.screen = Screen::Board,
            KeyCode::Enter => {
                if self.screen == Screen::Filter {
                    self.filter = self.input.trim().to_owned();
                    self.column = 0;
                    self.row = 0;
                    self.ensure_selection();
                    self.screen = Screen::Board;
                } else if let Some(id) = self.selected {
                    match self.repo.comment(id, &self.input) {
                        Ok(()) => { self.reload(); self.screen = Screen::Board; }
                        Err(error) => self.message = Some(error.to_string()),
                    }
                }
            }
            KeyCode::Backspace => { self.input.pop(); }
            KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::CONTROL) => self.input.push(character),
            _ => {}
        }
    }

    fn form_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.screen = Screen::Board,
            KeyCode::Enter => self.submit_form(false),
            KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => self.submit_form(true),
            KeyCode::Backspace => { self.draft.title.pop(); }
            KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::CONTROL) => self.draft.title.push(character),
            _ => {}
        }
    }

    fn edit_in_editor(&mut self) {
        let Some(ticket) = self.selected_ticket().cloned() else { return };
        let result = (|| -> anyhow::Result<()> {
            let mut file = tempfile::NamedTempFile::new()?;
            writeln!(file, "{}\n\n{}", ticket.title, ticket.description.as_deref().unwrap_or_default())?;
            file.flush()?;

            let editor = std::env::var_os("VISUAL")
                .or_else(|| std::env::var_os("EDITOR"))
                .unwrap_or_else(|| "hx".into());
            disable_raw_mode()?;
            execute!(io::stdout(), LeaveAlternateScreen, DisableMouseCapture)?;
            let status = Command::new(editor).arg(file.path()).status();
            enable_raw_mode()?;
            execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture)?;
            self.terminal_reset = true;
            let status = status.context("launching editor")?;
            if !status.success() {
                anyhow::bail!("editor exited with {status}");
            }

            let contents = std::fs::read_to_string(file.path())?;
            let mut lines = contents.lines();
            let title = lines.next().unwrap_or_default().trim().to_owned();
            let description = lines.collect::<Vec<_>>().join("\n").trim().to_owned();
            let mut draft = TicketDraft::from_ticket(&ticket);
            draft.title = title;
            draft.description = description;
            self.repo.update(ticket.id, &ticket, &draft)?;
            Ok(())
        })();
        match result {
            Ok(()) => self.reload(),
            Err(error) => self.message = Some(error.to_string()),
        }
    }

    fn submit_form(&mut self, edit: bool) {
        let result = self.repo.create(&self.draft);
        match result {
            Ok(id) => {
                self.backlog = true;
                self.reload();
                self.selected = Some(id);
                self.row = self.visible_backlog().iter().position(|ticket| ticket.id == id).unwrap_or(0);
                self.screen = Screen::Board;
                if edit {
                    self.edit_in_editor();
                }
            }
            Err(error) => self.message = Some(error.to_string()),
        }
    }

    pub fn take_terminal_reset(&mut self) -> bool {
        std::mem::take(&mut self.terminal_reset)
    }

    pub fn mouse(&mut self, event: MouseEvent) {
        if event.kind != MouseEventKind::Down(MouseButton::Left) || self.screen != Screen::Board {
            return;
        }
        if let Some((_, id)) = self.card_hits.iter().find(|(rect, _)| rect.contains((event.column, event.row).into())) {
            self.selected = Some(*id);
            if self.backlog {
                let ids: Vec<_> = self.visible_backlog().iter().map(|item| item.id).collect();
                self.row = ids.iter().position(|candidate| candidate == id).unwrap_or(0);
            } else if let Some(column) = self.selected_ticket().and_then(|ticket| Column::of(ticket.state)) {
                self.column = column as usize;
                let ids: Vec<_> = self.visible_in(column).iter().map(|item| item.id).collect();
                self.row = ids.iter().position(|candidate| candidate == id).unwrap_or(0);
            }
        }
    }

    pub fn render(&mut self, frame: &mut Frame) {
        self.card_hits.clear();
        let area = frame.area();
        let chunks = Layout::default().direction(Direction::Vertical).constraints([
            Constraint::Length(2), Constraint::Min(3), Constraint::Length(2),
        ]).split(area);
        let title = if self.filter.is_empty() {
            self.cwd.display().to_string()
        } else {
            format!("{}  /{}", self.cwd.display(), self.filter)
        };
        frame.render_widget(Paragraph::new(title).style(Style::default().add_modifier(Modifier::BOLD)), chunks[0]);

        if self.backlog {
            self.render_backlog(frame, chunks[1]);
        } else if area.width < 72 {
            self.render_column(frame, chunks[1], self.column);
        } else {
            let columns = Layout::default().direction(Direction::Horizontal).constraints([
                Constraint::Ratio(1, 3), Constraint::Ratio(1, 3), Constraint::Ratio(1, 3),
            ]).split(chunks[1]);
            for (index, rect) in columns.iter().enumerate() {
                self.render_column(frame, *rect, index);
            }
        }
        let footer = self.message.as_deref().unwrap_or("jk navigate  H/L move  b board/backlog  Enter detail  a add  e edit  c comment  x archive  / filter  ? help");
        frame.render_widget(Paragraph::new(footer).style(Style::default().fg(if self.message.is_some() { Color::Red } else { Color::DarkGray })), chunks[2]);

        match self.screen {
            Screen::Detail => self.render_detail(frame),
            Screen::Form => self.render_form(frame),
            Screen::Comment => self.render_input(frame, "Comment"),
            Screen::Filter => self.render_input(frame, "Filter"),
            Screen::Help => self.render_help(frame),
            Screen::ArchiveConfirm => self.popup(frame, "Archive ticket", "Set this ticket to invalid?\n\ny confirm  n cancel".into()),
            Screen::Board => {}
        }
    }

    fn render_backlog(&mut self, frame: &mut Frame, area: Rect) {
        let tickets: Vec<_> = self.visible_backlog().into_iter().cloned().collect();
        let block = Block::default()
            .borders(Borders::TOP)
            .title(format!(" Backlog ({}) ", tickets.len()))
            .title_style(Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD))
            .border_style(Style::default().fg(Color::Magenta));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let start = if self.row >= inner.height as usize {
            self.row + 1 - inner.height as usize
        } else {
            0
        };

        for (offset, ticket) in tickets.into_iter().skip(start).take(inner.height as usize).enumerate() {
            let rect = Rect { x: inner.x, y: inner.y + offset as u16, width: inner.width, height: 1 };
            let selected = self.selected == Some(ticket.id);
            let owner = ticket
                .assigned
                .as_deref()
                .map(display_identity)
                .unwrap_or_else(|| display_identity(&ticket.created_by));
            let priority = ticket.priority.map(|value| format!("P{value}" )).unwrap_or_else(|| "  ".into());
            let description = ticket.description.as_deref().unwrap_or_default().replace('\n', " ");
            let line = format!(" {priority:<4} {:<24} {:<16} {description}", ticket.title, owner);
            let style = if selected {
                Style::default().fg(Color::White).bg(Color::Rgb(35, 35, 35)).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Gray)
            };
            frame.render_widget(Paragraph::new(line).style(style), rect);
            self.card_hits.push((rect, ticket.id));
        }
    }

    fn render_column(&mut self, frame: &mut Frame, area: Rect, index: usize) {
        const CARD_HEIGHT: u16 = 7;

        let column = Column::ALL[index];
        let color = column_color(column);
        let tickets: Vec<_> = self.visible_in(column).into_iter().cloned().collect();
        let active = index == self.column;
        let borders = if index < 2 {
            Borders::TOP | Borders::RIGHT
        } else {
            Borders::TOP
        };
        let heading = Style::default()
            .fg(color)
            .add_modifier(if active { Modifier::BOLD } else { Modifier::empty() });
        frame.render_widget(
            Block::default()
                .borders(borders)
                .title(format!(" {} ({}) ", column.title(), tickets.len()))
                .title_style(heading)
                .border_style(Style::default().fg(color)),
            area,
        );

        let inner = Rect {
            x: area.x + 1,
            y: area.y + 2,
            width: area.width.saturating_sub(if index < 2 { 3 } else { 2 }),
            height: area.height.saturating_sub(2),
        };
        let capacity = (inner.height / CARD_HEIGHT).max(1) as usize;
        let start = if active && self.row >= capacity {
            self.row + 1 - capacity
        } else {
            0
        };

        for (visible_row, ticket) in tickets.into_iter().skip(start).take(capacity).enumerate() {
            let rect = Rect {
                x: inner.x,
                y: inner.y + visible_row as u16 * CARD_HEIGHT,
                width: inner.width,
                height: CARD_HEIGHT.min(inner.height.saturating_sub(visible_row as u16 * CARD_HEIGHT)),
            };
            if rect.height < 3 {
                break;
            }

            let selected = self.selected == Some(ticket.id);
            let border_color = if selected { Color::White } else { color };
            let card_style = if selected {
                Style::default().bg(Color::Rgb(35, 35, 35))
            } else {
                Style::default()
            };
            frame.render_widget(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!(" {} ", ticket.title))
                    .title_style(Style::default().fg(border_color).add_modifier(Modifier::BOLD))
                    .border_style(Style::default().fg(border_color))
                    .style(card_style),
                rect,
            );

            let description = ticket.description.as_deref().filter(|text| !text.is_empty()).unwrap_or("No description");
            let body = Rect {
                x: rect.x + 1,
                y: rect.y + 1,
                width: rect.width.saturating_sub(2),
                height: rect.height.saturating_sub(3),
            };
            frame.render_widget(
                Paragraph::new(description)
                    .style(card_style.fg(Color::Gray))
                    .wrap(Wrap { trim: true }),
                body,
            );

            let identity = ticket.assigned.as_deref().unwrap_or(&ticket.created_by);
            let owner = self
                .author_names
                .get(identity)
                .cloned()
                .unwrap_or_else(|| display_identity(identity));
            let priority = ticket.priority.map(|value| format!(" · P{value}")).unwrap_or_default();
            let footer = Rect {
                x: rect.x + 1,
                y: rect.bottom().saturating_sub(2),
                width: rect.width.saturating_sub(2),
                height: 1,
            };
            frame.render_widget(
                Paragraph::new(format!("{} · {}{}", owner, ticket.state, priority))
                    .style(card_style.fg(color)),
                footer,
            );
            self.card_hits.push((rect, ticket.id));
        }
    }

    fn render_detail(&self, frame: &mut Frame) {
        let Some(ticket) = self.selected_ticket() else { return };
        let tags = ticket.tags.iter().cloned().collect::<Vec<_>>().join(", ");
        let dependencies = ticket.depends_on.iter().map(|id| id.to_string().chars().take(6).collect::<String>()).collect::<Vec<_>>().join(", ");
        let comments = ticket.comments.iter().map(|comment| format!("{}: {}", comment.author, comment.body)).collect::<Vec<_>>().join("\n\n");
        let body = format!("{}\n{}:{}  assignee: {}  priority: {}  points: {}\ntags: {}  milestone: {}  depends on: {}\n\n{}\n\n{}\n\nEsc to close",
            ticket.id, ticket.status, ticket.state, ticket.assigned.as_deref().unwrap_or("-"),
            ticket.priority.map(|v| v.to_string()).unwrap_or_else(|| "-".into()),
            ticket.points.map(|v| v.to_string()).unwrap_or_else(|| "-".into()), tags,
            ticket.milestone.as_deref().unwrap_or("-"), dependencies,
            ticket.description.as_deref().unwrap_or("No description"),
            if comments.is_empty() { "Comments\nNo comments".to_owned() } else { format!("Comments\n{comments}") });
        self.popup(frame, "Ticket", body);
    }

    fn render_form(&self, frame: &mut Frame) {
        let area = centered(frame.area(), 60, 18);
        frame.render_widget(Clear, area);
        let block = Block::default().borders(Borders::ALL).title(" New ticket ");
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let sections = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(inner);
        frame.render_widget(Paragraph::new(self.draft.title.as_str()), sections[0]);
        frame.render_widget(
            Paragraph::new("Enter create · Ctrl+e create & edit · Esc cancel")
                .style(Style::default().fg(Color::DarkGray)),
            sections[1],
        );
        frame.set_cursor_position((
            (sections[0].x + self.draft.title.chars().count() as u16)
                .min(sections[0].right().saturating_sub(1)),
            sections[0].y,
        ));
    }

    fn render_input(&self, frame: &mut Frame, title: &str) { self.popup(frame, title, format!("{}\n\nEnter apply  Esc cancel", self.input)); }
    fn render_help(&self, frame: &mut Frame) { self.popup(frame, "Help", "hjkl / arrows  navigate\nH / L  move ticket; Todo H sends to Backlog\nb  toggle Board / Backlog\nL in Backlog  promote to Todo\nEnter  details\nd  archive immediately in Todo; details elsewhere\na  create ticket in Backlog\ne  edit ticket\nc  comment\nx  archive as invalid\n/  filter\nr  refresh\nq  quit\n\nEsc to close".into()); }

    fn popup(&self, frame: &mut Frame, title: &str, body: String) {
        let lines = body.lines().map(|line| Line::raw(line.to_owned())).collect();
        self.popup_lines(frame, title, lines);
    }
    fn popup_lines(&self, frame: &mut Frame, title: &str, lines: Vec<Line<'_>>) {
        let area = centered(frame.area(), 80, 75);
        frame.render_widget(Clear, area);
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(Block::default().borders(Borders::ALL).title(title)), area);
    }
}

fn display_identity(identity: &str) -> String {
    identity
        .split_once('@')
        .map(|(local, _)| local)
        .unwrap_or(identity)
        .replace(['.', '_', '-'], " ")
        .split_whitespace()
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map(|first| first.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn column_color(column: Column) -> Color {
    match column {
        Column::Todo => Color::Yellow,
        Column::InProgress => Color::Cyan,
        Column::Done => Color::Green,
    }
}

fn empty_draft(assigned: String) -> TicketDraft {
    TicketDraft { title: String::new(), description: String::new(), assigned, priority: String::new(), tags: String::new() }
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let vertical = Layout::vertical([Constraint::Percentage((100 - height) / 2), Constraint::Percentage(height), Constraint::Percentage((100 - height) / 2)]).split(area);
    Layout::horizontal([Constraint::Percentage((100 - width) / 2), Constraint::Percentage(width), Constraint::Percentage((100 - width) / 2)]).split(vertical[1])[1]
}
