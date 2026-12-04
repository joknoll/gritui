use crate::app::notes;
use crate::app::widgets::{self, Pane};
use crate::highlight::StyledSpan;
use crate::repository::files::{Content, Mode};
use crate::{
    app::{
        App,
        diff::syntax_style,
        notes::DiffProjection,
        review::{Target, source_line},
        style,
        widgets::viewport_start,
    },
    paths::stored_path_label,
};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthChar;

impl App {
    fn draw_file_history(&self, frame: &mut Frame, list_area: Rect, diff_area: Rect) {
        let entries = match &self.files.content {
            Content::History(entries) => entries.as_slice(),
            _ => &[],
        };
        let list = Pane::new("File history", !self.files.source_focus)
            .detail(entries.len().to_string())
            .render(frame, list_area);
        let height = usize::from(list.height);
        let width = usize::from(list.width);
        let start = viewport_start(self.files.history_selected, entries.len(), height);
        let mut rows = entries
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(index, entry)| {
                widgets::list_row(
                    vec![
                        Span::styled(entry.id[..8].to_owned(), style::muted()),
                        Span::raw(format!(" {}  ", entry.subject)),
                        Span::styled(entry.author.clone(), style::muted()),
                    ],
                    width,
                    index == self.files.history_selected && !self.files.source_focus,
                )
            })
            .collect::<Vec<_>>();
        if let Content::Unavailable(error) = &self.files.content {
            rows.push(widgets::empty_row(error));
        } else if entries.is_empty() {
            rows.push(widgets::empty_row("No commits for this path"));
        }
        frame.render_widget(Paragraph::new(rows), list);
        let id = entries
            .get(self.files.history_selected)
            .map_or("", |entry| &entry.id[..8]);
        let path = self.files.path.as_deref().map_or_default(stored_path_label);
        let inner = Pane::new(&path, self.files.source_focus)
            .detail(id)
            .render(frame, diff_area);
        let mut rows = Vec::new();
        if let Some(error) = &self.files.history_error {
            rows.push(widgets::empty_row(error));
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
            rows.push(widgets::empty_row("Loading diff…"));
        }
        frame.render_widget(Paragraph::new(rows), inner);
    }

    pub(in crate::app) fn draw_source_view(&self, frame: &mut Frame, area: Rect) {
        let [tree_area, source_area] = widgets::columns(
            frame,
            area,
            [
                Constraint::Percentage(self.settings.status_pane_percent),
                Constraint::Min(1),
            ],
        );
        if self.files.request.mode == Mode::History {
            self.draw_file_history(frame, tree_area, source_area);
            return;
        }
        let tree = Pane::new("Tracked files", !self.files.source_focus)
            .detail(self.files.tree.file_count().to_string())
            .render(frame, tree_area);
        let rows = widgets::tree_lines(
            &self.files.tree,
            usize::from(tree.height),
            usize::from(tree.width),
            !self.files.source_focus,
            |()| Span::raw(" "),
        );
        frame.render_widget(Paragraph::new(rows), tree);
        let path = self.files.path.as_deref().map_or_default(stored_path_label);
        let lines = match &self.files.content {
            Content::Source(source) => {
                let count = source.lines.len();
                format!(
                    "source · {count} {}",
                    if count == 1 { "line" } else { "lines" }
                )
            }
            _ => String::new(),
        };
        let inner = Pane::new(
            if path.is_empty() { "Source" } else { &path },
            self.files.source_focus,
        )
        .detail(lines)
        .render(frame, source_area);
        let height = inner.height as usize;
        let start = self.files.selected.saturating_sub(height);
        let mut rows = notes::RowProjection::new(height);
        let editing = self.notes.editor.is_some();
        for note in self.review.notes() {
            if matches!(&note.target, Target::Source { path, range: None } if Some(path) == self.files.path.as_ref())
            {
                self.project_note(&mut rows, note, inner.width as usize, height);
            }
        }
        if let Some(editor) = &self.notes.editor
            && matches!(editor.target, Target::Source { range: None, .. })
        {
            rows.push_editor(editor, inner.width as usize, height);
        }
        match &self.files.content {
            Content::Unavailable(message) => {
                rows.push(widgets::empty_row(message));
                if let Some(editor) = &self.notes.editor
                    && matches!(editor.target, Target::Source { range: Some(_), .. })
                {
                    rows.push_editor(editor, inner.width as usize, height);
                }
            }
            Content::Source(source) => {
                if source.lines.is_empty()
                    && let Some(editor) = &self.notes.editor
                    && matches!(editor.target, Target::Source { range: Some(_), .. })
                {
                    rows.push_editor(editor, inner.width as usize, height);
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
                    let background = widgets::selection_style(selected)
                        .bg
                        .unwrap_or(Color::Reset);
                    let annotated = self.review.notes().iter().any(|note| !note.stale && matches!(&note.target,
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
                                style::palette().accent
                            } else if annotated {
                                style::palette().comment
                            } else {
                                style::palette().muted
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
                    for note in self.review.notes() {
                        if matches!(&note.target, Target::Source { path, range: Some((_, end)) } if Some(path) == self.files.path.as_ref() && (*end as usize == index + 1 || self.notes.active == Some(note.id) && index == self.files.selected))
                        {
                            self.project_note(&mut rows, note, inner.width as usize, height);
                        }
                    }
                    if let Some(editor) = &self.notes.editor
                        && matches!(editor.target, Target::Source { range: Some(_), .. })
                        && index == self.files.selected
                    {
                        rows.push_editor(editor, inner.width as usize, height);
                    }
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
