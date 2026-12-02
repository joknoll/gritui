use crate::app::notes;
use crate::highlight::StyledSpan;
use crate::{
    app::{
        App, chrome,
        diff::syntax_style,
        notes::{DiffProjection, note_editor_cursor_row, note_editor_lines, note_lines},
        review::{Target, source_line},
        view::viewport_start,
    },
    path_label::byte_path_label,
};
use crate::{
    path_label::stored_path_label,
    path_tree::RowKind,
    repository::tracked_file::{Content, Mode},
};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use unicode_width::UnicodeWidthChar;

impl App {
    fn draw_file_history(&self, frame: &mut Frame, list_area: Rect, diff_area: Rect) {
        let height = list_area.height.saturating_sub(2) as usize;
        let entries = match &self.files.content {
            Content::History(entries) => entries.as_slice(),
            _ => &[],
        };
        let start = viewport_start(self.files.history_selected, entries.len(), height);
        let mut rows = entries
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(index, entry)| {
                Line::from(vec![
                    Span::styled(&entry.id[..8], Style::default().fg(Color::Magenta)),
                    Span::styled(
                        format!(" {}  ", entry.subject),
                        Style::default().fg(Color::White),
                    ),
                    Span::styled(&entry.author, Style::default().fg(Color::Green)),
                ])
                .style(chrome::selection_style(
                    index == self.files.history_selected && !self.files.source_focus,
                ))
            })
            .collect::<Vec<_>>();
        if let Content::Unavailable(error) = &self.files.content {
            rows.push(Line::raw(error));
        } else if entries.is_empty() {
            rows.push(Line::raw("No commits for this path"));
        }
        let border = chrome::panel_border;
        frame.render_widget(
            Paragraph::new(rows).block(
                Block::default()
                    .title("File history")
                    .borders(Borders::ALL)
                    .border_style(border(!self.files.source_focus)),
            ),
            list_area,
        );
        let id = entries
            .get(self.files.history_selected)
            .map_or("", |entry| &entry.id[..8]);
        let path = self.files.path.as_deref().map_or_default(stored_path_label);
        let title = format!("Diff  {id}  {path}");
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(border(self.files.source_focus));
        let inner = block.inner(diff_area);
        frame.render_widget(block, diff_area);
        let mut rows = Vec::new();
        if let Some(error) = &self.files.history_error {
            rows.push(Line::raw(error));
        } else if let Some(diff) = &self.files.history_diff {
            let path = entries
                .get(self.files.history_selected)
                .map_or_default(|entry| {
                    format!("{}:{}", entry.id, self.files.path.as_deref().unwrap_or(""))
                });
            rows = self.annotated_diff_rows(DiffProjection {
                diff,
                path: &path,
                syntax: &self.files.history_syntax,
                emphasis: &[],
                selected: self.files.selected,
                horizontal: self.files.horizontal,
                visual: self.files.visual,
                focused: self.files.source_focus,
                width: inner.width as usize,
                height: inner.height as usize,
            });
        } else if !entries.is_empty() {
            rows.push(Line::raw("Loading diff"));
        }
        frame.render_widget(Paragraph::new(rows), inner);
    }

    pub(in crate::app) fn draw_source_view(&self, frame: &mut Frame, area: Rect) {
        let [tree_area, source_area] = Layout::horizontal([
            Constraint::Percentage(self.settings.status_pane_percent),
            Constraint::Min(1),
        ])
        .areas(area);
        if self.files.request.mode == Mode::History {
            self.draw_file_history(frame, tree_area, source_area);
            return;
        }
        let height = tree_area.height.saturating_sub(2) as usize;
        let (index, count) = self.files.tree.selection();
        let width = usize::from(tree_area.width.saturating_sub(2));
        let rows = self
            .files
            .tree
            .rows(viewport_start(index, count, height), height)
            .map(|row| {
                let marker = match row.kind {
                    RowKind::Directory { collapsed: true } => "▸ ",
                    RowKind::Directory { collapsed: false } => "▾ ",
                    RowKind::File(()) => "  ",
                };
                Line::styled(
                    format!(
                        "{}{marker}{}",
                        "  ".repeat(row.depth.min(width / 2)),
                        byte_path_label(row.label)
                    ),
                    chrome::selection_style(row.selected && !self.files.source_focus),
                )
            })
            .collect::<Vec<_>>();
        frame.render_widget(
            Paragraph::new(rows).block(
                Block::default()
                    .title("Tracked files")
                    .borders(Borders::ALL)
                    .border_style(chrome::panel_border(!self.files.source_focus)),
            ),
            tree_area,
        );
        let title = format!(
            "{:?}  {}",
            self.files.request.mode,
            self.files.path.as_deref().map_or_default(stored_path_label)
        );
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(chrome::panel_border(self.files.source_focus));
        let inner = block.inner(source_area);
        frame.render_widget(block, source_area);
        let height = inner.height as usize;
        let start = self.files.selected.saturating_sub(height);
        let mut rows = notes::RowProjection::new(height);
        let editing = self.notes.editor.is_some();
        if self.files.request.mode == Mode::Source {
            for note in &self.review.draft.notes {
                if matches!(&note.target, Target::Source { path, range: None } if Some(path) == self.files.path.as_ref())
                {
                    if self.notes.active == Some(note.id) && !editing {
                        rows.focus_here(0);
                    }
                    if self
                        .notes
                        .editor
                        .as_ref()
                        .is_none_or(|editor| editor.id != Some(note.id))
                    {
                        rows.extend(note_lines(note, inner.width as usize, height));
                    }
                }
            }
        }
        if let Some(editor) = &self.notes.editor
            && matches!(editor.target, Target::Source { range: None, .. })
        {
            rows.focus_here(note_editor_cursor_row(editor, inner.width as usize, height));
            rows.extend(note_editor_lines(editor, inner.width as usize, height));
        }
        match &self.files.content {
            Content::Unavailable(message) => {
                rows.push(Line::styled(
                    message.as_str(),
                    Style::default().fg(Color::DarkGray),
                ));
                if let Some(editor) = &self.notes.editor
                    && matches!(editor.target, Target::Source { range: Some(_), .. })
                {
                    rows.focus_here(note_editor_cursor_row(editor, inner.width as usize, height));
                    rows.extend(note_editor_lines(editor, inner.width as usize, height));
                }
            }
            Content::Source(source) => {
                if source.lines.is_empty()
                    && let Some(editor) = &self.notes.editor
                    && matches!(editor.target, Target::Source { range: Some(_), .. })
                {
                    rows.focus_here(note_editor_cursor_row(editor, inner.width as usize, height));
                    rows.extend(note_editor_lines(editor, inner.width as usize, height));
                }
                let end = self.files.selected.saturating_add(height).saturating_add(1);
                for (index, text) in source.lines.iter().enumerate().take(end).skip(start) {
                    if index == self.files.selected && !editing && self.notes.active.is_none() {
                        rows.focus_here(0);
                    }
                    let editor_targeted = self.notes.editor.as_ref().is_some_and(|editor| matches!(&editor.target,
                        Target::Source { path, range: Some((start, end)) } if Some(path) == self.files.path.as_ref() && index >= (*start as usize).saturating_sub(1) && index < *end as usize));
                    let selected = editor_targeted
                        || !editing
                            && self.files.source_focus
                            && (index == self.files.selected
                                || self.files.visual.is_some_and(|v| {
                                    index >= v.min(self.files.selected)
                                        && index <= v.max(self.files.selected)
                                }));
                    let background = chrome::selection_style(selected).bg.unwrap_or(Color::Reset);
                    let annotated = self.review.draft.notes.iter().any(|note| !note.stale && matches!(&note.target,
                        Target::Source { path, range: Some((start, end)) } if Some(path) == self.files.path.as_ref() && source_line(index) >= *start && source_line(index) <= *end));
                    let selected_range = !editing && selected && self.files.visual.is_some();
                    let marker = if editor_targeted || selected_range {
                        "▌"
                    } else if annotated {
                        "│"
                    } else {
                        " "
                    };
                    let mut spans = vec![Span::styled(
                        format!("{:6}{marker}", index + 1),
                        Style::default()
                            .fg(if editor_targeted || selected_range {
                                Color::Cyan
                            } else if annotated {
                                Color::Yellow
                            } else {
                                Color::DarkGray
                            })
                            .bg(background),
                    )];
                    spans.extend(source_spans(
                        text,
                        self.files.syntax.get(index).map_or_default(Vec::as_slice),
                        self.files.horizontal,
                        inner.width.saturating_sub(7) as usize,
                        background,
                    ));
                    rows.push(Line::from(spans));
                    for note in &self.review.draft.notes {
                        if matches!(&note.target, Target::Source { path, range: Some((_, end)) } if Some(path) == self.files.path.as_ref() && (*end as usize == index + 1 || self.notes.active == Some(note.id) && index == self.files.selected))
                        {
                            if self.notes.active == Some(note.id) && !editing {
                                rows.focus_here(0);
                            }
                            if self
                                .notes
                                .editor
                                .as_ref()
                                .is_none_or(|editor| editor.id != Some(note.id))
                            {
                                rows.extend(note_lines(note, inner.width as usize, height));
                            }
                        }
                    }
                    if let Some(editor) = &self.notes.editor
                        && matches!(editor.target, Target::Source { range: Some(_), .. })
                        && index == self.files.selected
                    {
                        rows.focus_here(note_editor_cursor_row(
                            editor,
                            inner.width as usize,
                            height,
                        ));
                        rows.extend(note_editor_lines(editor, inner.width as usize, height));
                    }
                }
            }
            Content::Blame(lines) => {
                for (index, line) in lines
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(height.saturating_mul(2).saturating_add(1))
                {
                    if index == self.files.selected {
                        rows.focus_here(0);
                    }
                    let id = line.commit.map_or_else(
                        || "worktree".to_owned(),
                        |commit| commit.to_string()[..8].to_owned(),
                    );
                    let prefix = format!("{id} {} {:6} ", line.author, index + 1);
                    let background = chrome::selection_style(
                        self.files.source_focus && index == self.files.selected,
                    )
                    .bg
                    .unwrap_or(Color::Reset);
                    let mut spans = vec![Span::raw(prefix)];
                    spans.extend(source_spans(
                        &line.text,
                        &[],
                        self.files.horizontal,
                        inner.width.saturating_sub(24) as usize,
                        background,
                    ));
                    rows.push(Line::from(spans));
                }
            }
            Content::History(_) => {}
        }
        let rows = rows.finish();
        frame.render_widget(Paragraph::new(rows), inner);
    }
}

pub(super) fn source_spans<'a>(
    text: &'a str,
    syntax: &[StyledSpan],
    horizontal: usize,
    width: usize,
    background: Color,
) -> Vec<Span<'a>> {
    let mut column = 0;
    let mut spans = Vec::new();
    for (byte, ch) in text.char_indices() {
        let cells = if ch == '\t' {
            4 - column % 4
        } else {
            ch.width().unwrap_or(0)
        };
        if column >= horizontal.saturating_add(width) {
            break;
        }
        if column >= horizontal && column + cells <= horizontal.saturating_add(width) {
            let style = syntax
                .iter()
                .find(|span| byte >= span.start && byte < span.end)
                .map_or(Style::default().bg(background), |span| {
                    syntax_style(span.style, background)
                });
            if ch == '\t' {
                spans.push(Span::styled(" ".repeat(cells), style));
            } else if !ch.is_control() {
                spans.push(Span::styled(&text[byte..byte + ch.len_utf8()], style));
            }
        }
        column += cells;
    }
    spans
}
