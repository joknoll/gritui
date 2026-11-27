use super::chrome::{fit, panel_border, selection_style};
use super::{
    App, Block, Borders, Color, Constraint, Frame, HistoryEntry, HistoryFocus, HistoryGraphRow,
    KeyCode, KeyEvent, Layout, Line, MoveSelection, Paragraph, Path, Rect, Span, Style,
    UnicodeWidthChar, UnicodeWidthStr, View, Wrap, format_commit_date, viewport_start,
};

pub(super) struct CommitLayout {
    id: String,
    decorations: Vec<String>,
    width: usize,
    text: String,
    rows: Vec<std::ops::Range<usize>>,
}

impl CommitLayout {
    fn new(entry: &HistoryEntry, width: usize) -> Self {
        let refs = if entry.decorations.is_empty() {
            String::new()
        } else {
            format!("\nRefs: {}", entry.decorations.join(", "))
        };
        let text = format!(
            "Author: {} <{}>\nDate: {}\nCommit: {}{}\n\n{}",
            entry.author,
            entry.email,
            format_commit_date(entry.time, entry.time_offset_minutes),
            entry.id,
            refs,
            entry.message
        );
        let text = text
            .chars()
            .map(|ch| {
                if ch.is_control() && ch != '\n' {
                    ' '
                } else {
                    ch
                }
            })
            .collect();
        let mut layout = Self {
            id: entry.id.clone(),
            decorations: entry.decorations.clone(),
            width,
            text,
            rows: Vec::new(),
        };
        layout.wrap(width);
        layout
    }

    fn wrap(&mut self, width: usize) {
        self.width = width;
        self.rows.clear();
        let mut start = 0;
        let mut used = 0;
        for (index, ch) in self.text.char_indices() {
            if ch == '\n' {
                self.rows.push(start..index);
                start = index + 1;
                used = 0;
                continue;
            }
            let columns = UnicodeWidthChar::width(ch).unwrap_or(0);
            if used > 0 && used + columns > width.max(1) {
                self.rows.push(start..index);
                start = index;
                used = 0;
            }
            used += columns;
        }
        self.rows.push(start..self.text.len());
    }

    fn visible_lines(&self, start: usize, height: usize) -> Vec<Line<'_>> {
        self.rows
            .iter()
            .skip(start)
            .take(height)
            .map(|range| Line::raw(&self.text[range.clone()]))
            .collect()
    }
}

impl App {
    pub(super) fn handle_history_detail_key(&mut self, key: KeyEvent) -> bool {
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            self.history_focus = match (self.history_focus, key.code == KeyCode::BackTab) {
                (HistoryFocus::Files, false) | (HistoryFocus::Commit, true) => HistoryFocus::Diff,
                (HistoryFocus::Diff, false) | (HistoryFocus::Files, true) => HistoryFocus::Commit,
                _ => HistoryFocus::Files,
            };
            self.diff_fullscreen = false;
            self.pending_g = false;
            if self.history_focus == HistoryFocus::Diff {
                self.request_history_diff();
            }
            return true;
        }
        if self.history_focus == HistoryFocus::Diff {
            return self.handle_history_diff_key(key);
        }
        if key.code == KeyCode::Esc {
            if self.history_focus == HistoryFocus::Commit {
                self.history_focus = HistoryFocus::Files;
            } else {
                self.history_detail = false;
            }
            self.pending_g = false;
            return true;
        }
        if key.code == KeyCode::Char('r') {
            return self.edit_history_message();
        }
        let pending_g = std::mem::take(&mut self.pending_g);
        if self.history_focus == HistoryFocus::Commit {
            let (height, max_scroll) = self.metrics.history_commit_viewport;
            let old = self.history_commit_scroll;
            let page = height.saturating_sub(1).max(1);
            self.history_commit_scroll = match key.code {
                KeyCode::Down | KeyCode::Char('j') => old.saturating_add(1),
                KeyCode::Up | KeyCode::Char('k') => old.saturating_sub(1),
                KeyCode::PageDown => old.saturating_add(page),
                KeyCode::PageUp => old.saturating_sub(page),
                KeyCode::Home => 0,
                KeyCode::End | KeyCode::Char('G') => max_scroll,
                KeyCode::Char('g') if pending_g => 0,
                KeyCode::Char('g') => {
                    self.pending_g = true;
                    return true;
                }
                _ => return false,
            }
            .min(max_scroll);
            return self.history_commit_scroll != old;
        }
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.move_history_file(MoveSelection::Down),
            KeyCode::Up | KeyCode::Char('k') => self.move_history_file(MoveSelection::Up),
            KeyCode::PageDown => self.move_history_file(MoveSelection::PageDown),
            KeyCode::PageUp => self.move_history_file(MoveSelection::PageUp),
            KeyCode::Home => self.move_history_file(MoveSelection::Top),
            KeyCode::End | KeyCode::Char('G') => self.move_history_file(MoveSelection::End),
            KeyCode::Char('g') if pending_g => self.move_history_file(MoveSelection::Top),
            KeyCode::Char('g') => {
                self.pending_g = true;
                true
            }
            KeyCode::Left | KeyCode::Char('h') => self.move_history_file(MoveSelection::Left),
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Enter => {
                if self.history_tree.selected_file().is_some() {
                    self.request_history_diff();
                    self.history_focus = HistoryFocus::Diff;
                    true
                } else {
                    self.move_history_file(MoveSelection::Right)
                }
            }
            _ => false,
        }
    }

    pub(super) fn ensure_history_file_selected(&mut self) {
        if self.history_tree.selected_file().is_none()
            && let Some(path) = self
                .history
                .get(self.history_selected)
                .and_then(|entry| entry.files.first())
                .map(|file| file.path.clone())
        {
            self.history_tree.select_file(Path::new(&path));
        }
    }

    pub(super) fn clear_history_diff(&mut self) {
        if self.view == View::History || self.history_diff.is_some() {
            self.diff = None;
            self.diff_key = None;
            self.syntax.clear();
            self.emphasis.clear();
            self.diff_selected = 0;
            self.diff_horizontal = 0;
            self.visual_anchor = None;
            self.active_note = None;
            self.pending_note_delete = false;
        }
        self.history_diff = None;
        self.history_diff_request = None;
    }

    pub(super) fn draw_history(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut super::RenderState,
    ) {
        if self.history_branches {
            self.draw_branches(frame, area);
            return;
        }
        if self.history_detail {
            if self.diff_fullscreen {
                self.draw_history_diff(frame, area);
            } else if area.width < 100 {
                match self.history_focus {
                    HistoryFocus::Files => self.draw_history_files(frame, area, render),
                    HistoryFocus::Diff => self.draw_history_diff(frame, area),
                    HistoryFocus::Commit => self.draw_history_commit(frame, area, render),
                }
            } else {
                let [sidebar, diff] =
                    Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)])
                        .areas(area);
                self.draw_history_sidebar(frame, sidebar, render);
                self.draw_history_diff(frame, diff);
            }
            return;
        }
        if area.width >= 100 {
            let [list, sidebar] =
                Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)])
                    .areas(area);
            self.draw_history_list(frame, list, render.unix_seconds);
            self.draw_history_sidebar(frame, sidebar, render);
        } else {
            self.draw_history_list(frame, area, render.unix_seconds);
        }
    }

    fn draw_history_sidebar(&self, frame: &mut Frame, area: Rect, render: &mut super::RenderState) {
        let [commit, files] =
            Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(area);
        self.draw_history_commit(frame, commit, render);
        self.draw_history_files(frame, files, render);
    }

    fn draw_history_list(&self, frame: &mut Frame, area: Rect, now: u64) {
        let height = area.height.saturating_sub(2) as usize;
        let width = area.width.saturating_sub(2) as usize;
        let start = viewport_start(self.history_selected, self.history.len(), height);
        let visible = height.min(self.history.len().saturating_sub(start));
        let graph_width = self
            .history_graph
            .iter()
            .skip(start)
            .take(visible)
            .map(|row| row.cells.len())
            .max()
            .unwrap_or(1)
            .min(9)
            .min(width.saturating_sub(2));

        let lines = self
            .history
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(index, entry)| {
                history_row(
                    entry,
                    self.history_graph.get(index),
                    graph_width,
                    width,
                    now,
                    index == self.history_selected,
                )
            })
            .collect::<Vec<_>>();
        let title = if self.history_loading {
            format!("Commits · {} loaded · loading…", self.history.len())
        } else if self.history_query.is_empty() {
            format!(
                "Commits · {}/{}",
                self.history_selected
                    .saturating_add(1)
                    .min(self.history.len()),
                self.history.len()
            )
        } else {
            format!(
                "Commits · search {}/{}",
                self.history_match
                    .saturating_add(1)
                    .min(self.history_matches.len()),
                self.history_matches.len()
            )
        };
        let lines = if self.history.is_empty() {
            vec![Line::styled(
                if self.history_loading {
                    "Loading commits…"
                } else {
                    "No commits"
                },
                Style::default().fg(Color::DarkGray),
            )]
        } else {
            lines
        };
        frame.render_widget(
            Paragraph::new(lines).block(history_block(title, true)),
            area,
        );
    }

    fn draw_history_diff(&self, frame: &mut Frame, area: Rect) {
        let current = self
            .history
            .get(self.history_selected)
            .zip(self.history_tree.selected_file());
        if self.history_diff.as_ref().is_some_and(|(id, path)| {
            current.is_some_and(|(entry, file)| entry.id == *id && file.full_path_str() == path)
        }) && self.diff.is_some()
        {
            self.draw_diff(frame, area);
        } else {
            let text = if self.history_diff_request.is_some() {
                "Loading commit diff…"
            } else if self
                .history
                .get(self.history_selected)
                .is_none_or(|entry| entry.files.is_empty())
            {
                "This commit has no changed files"
            } else {
                "Select a file to view its diff"
            };
            frame.render_widget(
                Paragraph::new(text)
                    .wrap(Wrap { trim: false })
                    .block(history_block(
                        "Diff".into(),
                        self.history_focus == HistoryFocus::Diff,
                    )),
                area,
            );
        }
    }

    fn draw_history_commit(&self, frame: &mut Frame, area: Rect, render: &mut super::RenderState) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(panel_border(
                self.history_detail && self.history_focus == HistoryFocus::Commit,
            ));
        let inner = block.inner(area);
        let Some(entry) = self.history.get(self.history_selected) else {
            frame.render_widget(
                Paragraph::new("No commit selected").block(block.title("Commit")),
                area,
            );
            return;
        };
        let cached = &mut render.history_commit_layout;
        let width = inner.width as usize;
        if cached
            .as_ref()
            .is_none_or(|layout| layout.id != entry.id || layout.decorations != entry.decorations)
        {
            *cached = Some(CommitLayout::new(entry, width));
        }
        let layout = cached.as_mut().expect("selected commit cached above");
        if layout.width != width {
            layout.wrap(width);
        }
        let height = inner.height as usize;
        let max_scroll = layout.rows.len().saturating_sub(height);
        render.metrics.history_commit_viewport = (height, max_scroll);
        let scroll = self.history_commit_scroll.min(max_scroll);
        let title = if max_scroll > 0 {
            format!("Commit · {}/{}", scroll + 1, max_scroll + 1)
        } else {
            "Commit".into()
        };
        frame.render_widget(
            Paragraph::new(layout.visible_lines(scroll, height)).block(block.title(title)),
            area,
        );
    }

    fn draw_history_files(&self, frame: &mut Frame, area: Rect, render: &mut super::RenderState) {
        let height = area.height.saturating_sub(2) as usize;
        let width = area.width.saturating_sub(2) as usize;
        render.metrics.history_tree_height = Some(height);
        let visual = self
            .history_tree
            .visual_selection()
            .copied()
            .unwrap_or(crate::file_tree::VisualSelection { count: 0, index: 0 });
        let start = viewport_start(visual.index, visual.count, height);
        let entry = self.history.get(self.history_selected);
        let lines = self
            .history_tree
            .iterate(start, height)
            .map(|(item, selected)| {
                let status = entry
                    .and_then(|entry| {
                        entry
                            .files
                            .iter()
                            .find(|file| file.path == item.info().full_path_str())
                    })
                    .map(|file| file.status);
                let indent = "  ".repeat(item.info().indent() as usize);
                let text = match status {
                    Some(status) => format!("{status} {indent}{}", item.info().path_str()),
                    None => format!(
                        "  {indent}{}{}",
                        if item.kind().is_path_collapsed() {
                            '▸'
                        } else {
                            '▾'
                        },
                        item.info().path_str()
                    ),
                };
                let style =
                    if selected && self.history_detail && self.history_focus == HistoryFocus::Files
                    {
                        selection_style(true)
                    } else {
                        Style::default().fg(if status.is_some() {
                            Color::Yellow
                        } else {
                            Color::Gray
                        })
                    };
                Line::styled(fit_text(&text, width, false), style)
            })
            .collect::<Vec<_>>();
        let title = format!("Files · {}", entry.map_or(0, |entry| entry.files.len()));
        frame.render_widget(
            Paragraph::new(lines).block(history_block(
                title,
                self.history_detail && self.history_focus == HistoryFocus::Files,
            )),
            area,
        );
    }
}

fn history_block(title: String, focused: bool) -> Block<'static> {
    Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(panel_border(focused))
}

fn history_row(
    entry: &HistoryEntry,
    graph: Option<&HistoryGraphRow>,
    graph_width: usize,
    width: usize,
    now: u64,
    selected: bool,
) -> Line<'static> {
    let author_width = if width >= 118 { 16 } else { 0 };
    let age_width = if width >= 58 { 8 } else { 0 };
    let hash_width = if width >= 38 { 8 } else { 0 };
    let metadata_width = [author_width, age_width, hash_width]
        .into_iter()
        .filter(|width| *width > 0)
        .map(|width| width + 1)
        .sum::<usize>();
    let graph_space = graph_width + usize::from(graph_width > 0);
    let message_width = width.saturating_sub(metadata_width + graph_space);
    let refs = if entry.decorations.is_empty() {
        String::new()
    } else {
        format!("[{}]", entry.decorations.join(", "))
    };
    let refs_width = UnicodeWidthStr::width(refs.as_str())
        .min(20)
        .min(message_width.saturating_sub(25));
    let refs_width = if refs_width < 3 { 0 } else { refs_width };
    let subject_width = message_width.saturating_sub(refs_width + usize::from(refs_width > 0));
    let mut spans = graph_spans(graph, graph_width);
    if graph_width > 0 {
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(
        fit_text(&entry.subject, subject_width, true),
        Style::default().fg(Color::White),
    ));
    if refs_width > 0 {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            fit_text(&refs, refs_width, true),
            Style::default().fg(Color::Cyan),
        ));
    }
    let muted = Style::default().fg(if selected {
        Color::Gray
    } else {
        Color::DarkGray
    });
    for (value, columns) in [
        (entry.author.clone(), author_width),
        (relative_age(entry.time, now), age_width),
        (entry.id.chars().take(8).collect(), hash_width),
    ] {
        if columns > 0 {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(fit_text(&value, columns, true), muted));
        }
    }
    Line::from(spans).style(if selected {
        selection_style(true)
    } else {
        Style::default()
    })
}

fn fit_text(value: &str, width: usize, pad: bool) -> String {
    let mut result = fit(value, width);
    let used = UnicodeWidthStr::width(result.as_str());
    if pad {
        result.push_str(&" ".repeat(width.saturating_sub(used)));
    }
    result
}

fn relative_age(time: i64, now: u64) -> String {
    let age = now.saturating_sub(u64::try_from(time).unwrap_or_default());
    match age {
        0..60 => "<1m ago".into(),
        60..3600 => format!("{}m ago", age / 60),
        3600..86_400 => format!("{}h ago", age / 3600),
        86_400..2_592_000 => format!("{}d ago", age / 86_400),
        2_592_000..31_536_000 => format!("{}mo ago", age / 2_592_000),
        _ => format!("{}y ago", age / 31_536_000),
    }
}

fn graph_spans(row: Option<&HistoryGraphRow>, width: usize) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let fallback = HistoryGraphRow {
        cells: vec!['●'],
        lane: 0,
    };
    let row = row.unwrap_or(&fallback);
    let node = row
        .cells
        .get(row.lane * 2)
        .copied()
        .filter(|cell| matches!(cell, '●' | '◆'))
        .unwrap_or('●');
    let overflow = row.cells.len() > width;
    if overflow && width < 3 {
        let mut spans = vec![Span::styled(
            node.to_string(),
            Style::default().fg(lane_color(row.lane)),
        )];
        if width == 2 {
            spans.push(Span::raw("…"));
        }
        return spans;
    }
    let visible = if overflow { width - 2 } else { row.cells.len() };
    let mut spans = row
        .cells
        .iter()
        .take(visible)
        .enumerate()
        .map(|(index, cell)| {
            let lane = if *cell == '─' { row.lane } else { index / 2 };
            Span::styled(cell.to_string(), Style::default().fg(lane_color(lane)))
        })
        .collect::<Vec<_>>();
    if overflow {
        spans.push(Span::styled("…", Style::default().fg(Color::DarkGray)));
        spans.push(Span::styled(
            if row.lane * 2 >= visible { node } else { ' ' }.to_string(),
            Style::default().fg(lane_color(row.lane)),
        ));
    } else {
        spans.push(Span::raw(" ".repeat(width.saturating_sub(visible))));
    }
    spans
}

fn lane_color(lane: usize) -> Color {
    const COLORS: [Color; 6] = [
        Color::Cyan,
        Color::Yellow,
        Color::Green,
        Color::Magenta,
        Color::Blue,
        Color::Red,
    ];
    COLORS[lane % COLORS.len()]
}

#[cfg(test)]
mod tests {
    use super::super::tests::TestApp;
    use super::super::{Completion, FileDiff, KeyModifiers};
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn entry() -> HistoryEntry {
        HistoryEntry {
            id: "12345678abcdef12345678abcdef12345678abcdef".into(),
            parents: vec![],
            subject: "Readable subject 界 with a longer explanation".into(),
            message: format!(
                "Readable subject\n\n{}",
                (0..50)
                    .map(|line| format!("Body line {line} with useful details\n"))
                    .collect::<Vec<_>>()
                    .concat()
            ),
            author: "Long author name 界".into(),
            email: "author@example.com".into(),
            time: 100,
            time_offset_minutes: 0,
            decorations: vec![
                "feature/a-rather-long-branch-name".into(),
                "origin/main".into(),
            ],
            files: (0..30)
                .map(|index| crate::repository::HistoryFile {
                    path: format!("file-{index:02}.rs"),
                    status: 'M',
                })
                .collect(),
        }
    }

    fn app() -> (tempfile::TempDir, TestApp) {
        let temp = tempfile::tempdir().expect("temporary repository");
        git2::Repository::init(temp.path()).expect("repository");
        let mut app = TestApp::new(temp.path().to_owned(), View::Status, 30, None, None);
        app.view = View::History;
        app.history = vec![entry()];
        app.history_graph = vec![HistoryGraphRow {
            cells: vec!['●'],
            lane: 0,
        }];
        app.sync_history_tree();
        (temp, app)
    }

    fn render(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        terminal
            .draw(|frame| {
                app.draw_history(
                    frame,
                    frame.area(),
                    &mut super::super::RenderState::default(),
                );
            })
            .expect("draw");
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect()
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn history_rows_prioritize_subject_and_fit_unicode_at_each_width() {
        let entry = entry();
        let graph = HistoryGraphRow {
            cells: vec!['●', '─', '╮'],
            lane: 0,
        };
        for width in [1usize, 2, 10, 38, 58, 78, 118, 158] {
            let row = history_row(
                &entry,
                Some(&graph),
                3.min(width.saturating_sub(2)),
                width,
                200,
                true,
            );
            assert_eq!(row.width(), width, "width {width}");
            let text = row.to_string();
            if width >= 78 {
                assert!(text.starts_with("●─╮ Readable subject"));
                assert!(text.contains("12345678"));
                assert!(text.contains('…'));
            }
            if width == 78 {
                assert!(!text.contains("Long author"));
            }
            if width >= 118 {
                assert!(text.contains("Long author"));
            }
        }
    }

    #[test]
    fn history_graph_overflow_keeps_every_commit_marker() {
        for lane in 0..8 {
            let mut cells = vec!['│'; 15];
            cells[lane * 2] = if lane % 2 == 0 { '◆' } else { '●' };
            let row = HistoryGraphRow { cells, lane };
            for width in [1, 2, 3, 9] {
                let rendered = Line::from(graph_spans(Some(&row), width));
                assert_eq!(rendered.width(), width);
                let text = rendered.to_string();
                assert!(text.contains(if lane % 2 == 0 { '◆' } else { '●' }));
                if width > 1 {
                    assert!(text.contains('…'));
                }
            }
        }
    }

    #[test]
    fn history_list_restores_right_sidebar_and_keeps_narrow_layout_readable() {
        let (_temp, mut app) = app();
        app.history_graph.extend((0..100).map(|_| HistoryGraphRow {
            cells: vec!['│'; 99],
            lane: 0,
        }));
        for (width, height) in [(80, 24), (120, 32), (160, 48), (3, 2)] {
            let rendered = render(&app, width, height);
            if width >= 80 {
                assert!(rendered.contains("Readable subject"));
                assert_eq!(rendered.contains("Author:"), width >= 100);
                assert_eq!(rendered.contains("Files · 30"), width >= 100);
            }
            if width >= 100 {
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal
                    .draw(|frame| {
                        app.draw_history(
                            frame,
                            frame.area(),
                            &mut super::super::RenderState::default(),
                        );
                    })
                    .unwrap();
                let buffer = terminal.backend().buffer();
                let sidebar_x = width * 60 / 100;
                let right = (0..height)
                    .map(|y| {
                        (sidebar_x..width)
                            .map(|x| buffer[(x, y)].symbol())
                            .collect::<String>()
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(right.contains("Author:"));
                assert!(right.contains("file-00.rs"));
                assert_eq!(buffer[(0, 1)].fg, Color::Cyan);
                assert_eq!(buffer[(sidebar_x, 1)].fg, Color::DarkGray);
                assert_eq!(buffer[(sidebar_x, height / 2 + 1)].fg, Color::DarkGray);
            }
        }
        app.history_graph = vec![HistoryGraphRow {
            cells: vec!['●'],
            lane: 0,
        }];
        app.history_graph.extend((0..100).map(|_| HistoryGraphRow {
            cells: vec!['│'; 99],
            lane: 0,
        }));
        let rendered = render(&app, 80, 3);
        assert!(rendered.contains("● Readable subject"));
    }

    #[test]
    fn history_details_focus_scroll_and_file_selection_survive_reentry() {
        let (_temp, mut app) = app();
        app.history_tree.select_file(Path::new("file-20.rs"));
        assert!(app.handle_history_key(key(KeyCode::Enter)));
        assert_eq!(app.history_focus, HistoryFocus::Files);
        let rendered = render(&app, 80, 24);
        assert!(rendered.contains("file-20.rs"));
        assert!(!rendered.contains("Author:"));
        assert!(app.handle_history_key(key(KeyCode::Tab)));
        assert_eq!(app.history_focus, HistoryFocus::Diff);
        assert!(app.handle_history_key(key(KeyCode::Tab)));
        assert_eq!(app.history_focus, HistoryFocus::Commit);
        let mut rendered = super::super::RenderState::default();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| app.draw_history(frame, frame.area(), &mut rendered))
            .unwrap();
        app.metrics = rendered.metrics;
        assert!(app.handle_history_key(key(KeyCode::PageDown)));
        let scroll = app.history_commit_scroll;
        assert!(scroll > 0);
        assert!(app.handle_history_key(key(KeyCode::Esc)));
        assert_eq!(app.history_focus, HistoryFocus::Files);
        assert!(app.handle_history_key(key(KeyCode::Esc)));
        assert!(!app.history_detail);
        assert!(app.handle_history_key(key(KeyCode::Char('l'))));
        assert_eq!(
            app.history_tree.selected_file().unwrap().full_path_str(),
            "file-20.rs"
        );
        assert_eq!(app.history_commit_scroll, scroll);
        assert!(app.handle_history_key(key(KeyCode::BackTab)));
        assert_eq!(app.history_focus, HistoryFocus::Commit);
        for width in [80, 120, 160, 80] {
            render(&app, width, 24);
            assert_eq!(app.history_commit_scroll, scroll);
            assert_eq!(
                app.history_tree.selected_file().unwrap().full_path_str(),
                "file-20.rs"
            );
        }
        assert!(app.handle_history_key(key(KeyCode::BackTab)));
        assert_eq!(app.history_focus, HistoryFocus::Diff);
        app.diff_fullscreen = true;
        assert!(app.handle_history_key(key(KeyCode::Esc)));
        assert!(!app.diff_fullscreen);
        assert_eq!(app.history_focus, HistoryFocus::Diff);
    }

    #[test]
    fn history_diff_reuse_preserves_scroll_and_rejects_obsolete_completions() {
        let (_temp, mut app) = app();
        app.history_detail = true;
        assert!(app.request_history_diff());
        let request = app.history_diff_request.clone().unwrap();
        app.complete(Completion::HistoryDiff {
            generation: request.0,
            id: request.1.clone(),
            path: request.2.clone(),
            result: Ok(FileDiff::default()),
        });
        assert!(app.history_diff.is_some());
        app.diff_selected = 17;
        app.diff_horizontal = 9;
        assert!(app.request_history_diff());
        assert_eq!(app.diff_selected, 17);
        assert_eq!(app.diff_horizontal, 9);
        assert!(app.history_diff_request.is_none());
        app.history_tree.select_file(Path::new("file-01.rs"));
        assert!(app.request_history_diff());
        assert!(app.history_diff.is_none());
        assert!(app.diff.is_none());
        assert_eq!(app.diff_selected, 0);
        app.complete(Completion::HistoryDiff {
            generation: request.0,
            id: request.1,
            path: request.2,
            result: Ok(FileDiff::default()),
        });
        assert!(app.diff.is_none());
        assert_eq!(app.history_diff_request.as_ref().unwrap().2, "file-01.rs");
        assert!(render(&app, 120, 32).contains("Loading commit diff"));
    }

    #[test]
    fn history_commit_wrap_exposes_complete_metadata_and_message() {
        let entry = entry();
        for width in [20, 46, 78] {
            let layout = CommitLayout::new(&entry, width);
            let lines = layout.visible_lines(0, usize::MAX);
            assert!(lines.iter().all(|line| line.width() <= width));
            let joined = lines.iter().map(ToString::to_string).collect::<String>();
            assert!(joined.contains(&entry.id));
            assert!(joined.contains(&entry.email));
            assert!(joined.contains("Body line 49"));
        }
        assert_eq!(relative_age(200, 100), "<1m ago");
        assert_eq!(relative_age(0, 3600), "1h ago");
    }

    #[test]
    fn history_commit_scroll_reuses_wrap_index_and_projects_only_the_viewport() {
        let (_temp, mut app) = app();
        app.history[0].message = "Long commit body with useful context\n".repeat(10_000);
        app.history_detail = true;
        app.history_focus = HistoryFocus::Commit;
        let mut rendered = super::super::RenderState::default();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| app.draw_history(frame, frame.area(), &mut rendered))
            .unwrap();
        let pointer = rendered
            .history_commit_layout
            .as_ref()
            .unwrap()
            .rows
            .as_ptr();
        app.metrics = rendered.metrics;
        app.handle_history_key(key(KeyCode::PageDown));
        terminal
            .draw(|frame| app.draw_history(frame, frame.area(), &mut rendered))
            .unwrap();
        let cached = &rendered.history_commit_layout;
        let layout = cached.as_ref().unwrap();
        assert_eq!(layout.rows.as_ptr(), pointer);
        let visible = layout.visible_lines(app.history_commit_scroll, 22);
        assert_eq!(visible.len(), 22);
        assert!(visible.iter().all(|line| line.width() <= 78));
    }
}
