use super::notes::{self, DiffProjection};
use crate::app::ui::widgets::{self, Pane};
use crate::highlight::StyledSpan;
use crate::repository::files::Mode;
use crate::{
    app::{
        App,
        review::source_line,
        ui::{diff::syntax_style, style::Palette, widgets::viewport_start},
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
    pub(in crate::app) fn draw_file_finder(
        frame: &mut Frame,
        area: Rect,
        finder: &crate::app::files::FileFinder,
        palette: &Palette,
    ) {
        let width = widgets::sheet_width(area);
        let query = widgets::fit(&finder.query, usize::MAX);
        let mut room = width.saturating_sub(3);
        let start = query
            .char_indices()
            .rev()
            .take_while(|(_, ch)| {
                let Some(left) = room.checked_sub(ch.width().unwrap_or_default()) else {
                    return false;
                };
                room = left;
                true
            })
            .last()
            .map_or(query.len(), |(i, _)| i);
        let mut body = vec![Line::from(vec![
            Span::styled("› ", palette.accent()),
            Span::raw(query.get(start..).unwrap_or_default()),
            Span::styled("▏", palette.accent()),
        ])];
        let height = usize::from(area.height.saturating_sub(4)).min(8);
        let first = viewport_start(finder.selected, finder.matches.len(), height);
        for (index, path) in finder.matches.iter().enumerate().skip(first).take(height) {
            let label = crate::repository::path::byte_path_label(path);
            body.push(widgets::list_row(
                palette,
                vec![Span::raw(widgets::fit(&label, width.saturating_sub(2)))],
                width,
                index == finder.selected,
            ));
        }
        if finder.matches.is_empty() {
            body.push(Line::styled("No matching tracked paths", palette.muted()));
        }
        widgets::sheet(
            palette,
            frame,
            area,
            widgets::heading(palette, "Find tracked path", ""),
            body,
        );
    }

    fn draw_file_history(
        &self,
        frame: &mut Frame,
        list_area: Rect,
        diff_area: Rect,
        palette: &Palette,
    ) {
        let entries = self.files.history_entries();
        let selection = self.files.history_selected();
        let list = Pane::new(palette, "File history", !self.files.source_focus)
            .detail(entries.len().to_string())
            .render(frame, list_area);
        let height = usize::from(list.height);
        let width = usize::from(list.width);
        let start = viewport_start(selection, entries.len(), height);
        let mut rows = entries
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(index, entry)| {
                widgets::list_row(
                    palette,
                    vec![
                        Span::styled(displayed_commit_id(&entry.id).to_owned(), palette.muted()),
                        Span::raw(format!(" {}  ", entry.subject)),
                        Span::styled(entry.author.clone(), palette.muted()),
                    ],
                    width,
                    index == selection && !self.files.source_focus,
                )
            })
            .collect::<Vec<_>>();
        if let Some(error) = self.files.message() {
            rows.push(widgets::empty_row(palette, error));
        } else if entries.is_empty() {
            rows.push(widgets::empty_row(palette, "No commits for this path"));
        }
        frame.render_widget(Paragraph::new(rows), list);
        let id = entries
            .get(selection)
            .map_or("", |entry| displayed_commit_id(&entry.id));
        let path = self.files.path().map_or_default(stored_path_label);
        let inner = Pane::new(palette, &path, self.files.source_focus)
            .detail(id)
            .render(frame, diff_area);
        let mut rows = Vec::new();
        if let Some(error) = self.files.history_error() {
            rows.push(widgets::empty_row(palette, error));
        } else if let Some(diff) = self.files.history_diff()
            && let Some(path) = self.review_diff_path()
        {
            rows = self.annotated_diff_rows(
                DiffProjection {
                    diff: &diff.file,
                    path: &path,
                    syntax: &diff.syntax,
                    emphasis: &[],
                    selected: self.files.selected(),
                    horizontal: self.files.horizontal(),
                    visual: self.files.visual,
                    focused: self.files.source_focus,
                    width: usize::from(inner.width),
                    height: usize::from(inner.height),
                },
                palette,
            );
        } else if !entries.is_empty() {
            rows.push(widgets::empty_row(palette, "Loading diff…"));
        }
        frame.render_widget(Paragraph::new(rows), inner);
    }

    pub(in crate::app) fn draw_source_view(
        &self,
        frame: &mut Frame,
        area: Rect,
        palette: &Palette,
    ) {
        let [tree_area, source_area] = widgets::columns(
            palette,
            frame,
            area,
            [
                Constraint::Percentage(self.settings.status_pane_percent),
                Constraint::Min(1),
            ],
        );
        if self.files.request.mode == Mode::History {
            self.draw_file_history(frame, tree_area, source_area, palette);
            return;
        }
        let tree = Pane::new(palette, "Tracked files", !self.files.source_focus)
            .detail(self.files.tree.file_count().to_string())
            .render(frame, tree_area);
        let rows = widgets::tree_lines(
            palette,
            &self.files.tree,
            usize::from(tree.height),
            usize::from(tree.width),
            !self.files.source_focus,
            |()| Span::raw(" "),
        );
        frame.render_widget(Paragraph::new(rows), tree);
        let path = self.files.path().map_or_default(stored_path_label);
        let lines = self.files.source().map_or_else(String::new, |loaded| {
            let count = loaded.source.lines.len();
            format!(
                "source · {count} {}",
                if count == 1 { "line" } else { "lines" }
            )
        });
        let inner = Pane::new(
            palette,
            if path.is_empty() { "Source" } else { &path },
            self.files.source_focus,
        )
        .detail(lines)
        .render(frame, source_area);
        let rows = self.source_rows(usize::from(inner.width), usize::from(inner.height), palette);
        frame.render_widget(Paragraph::new(rows), inner);
    }

    fn source_rows(&self, width: usize, height: usize, palette: &Palette) -> Vec<Line<'_>> {
        if height == 0 {
            return Vec::new();
        }
        let mut rows = notes::RowProjection::new(height);
        let path = self.files.path();
        let notes = self.review.notes().iter().filter_map(|note| {
            let (target_path, range) = note.target.source_location()?;
            (Some(target_path) == path).then_some((note, range))
        });
        for (note, _) in notes.clone().filter(|(_, range)| range.is_none()) {
            self.project_note(&mut rows, note, width, height, palette);
        }

        let editor = self.foreground.note_editor();
        let source_editor =
            editor.and_then(|editor| Some((editor, editor.target.source_location()?)));
        if let Some((editor, (_, None))) = source_editor {
            rows.push_editor(editor, width, height, palette);
        }
        let line_editor =
            source_editor.and_then(|(editor, (path, range))| Some((editor, path, range?)));
        let (lines, syntax) = if let Some(loaded) = self.files.source() {
            (loaded.source.lines.as_slice(), loaded.syntax.as_slice())
        } else if let Some(message) = self.files.message() {
            rows.push(widgets::empty_row(palette, message));
            (&[][..], &[][..])
        } else {
            return rows.finish();
        };
        if lines.is_empty() {
            if let Some((editor, _, _)) = line_editor {
                rows.push_editor(editor, width, height, palette);
            }
            return rows.finish();
        }

        let selected = self.files.selected();
        let visual = self.preview_selection().map(|(start, end)| start..=end);
        let start = selected.saturating_sub(height);
        let nearby = lines
            .iter()
            .enumerate()
            .skip(start)
            .take_while(|(index, _)| index.abs_diff(selected) <= height);
        let line_notes = notes.filter_map(|(note, range)| Some((note, range?)));
        let editor_range = line_editor
            .filter(|&(_, target_path, _)| Some(target_path) == path)
            .map(|(_, _, range)| range);
        let code_width = width.checked_sub(7);
        for (index, text) in nearby {
            let Some(number) = source_line(index) else {
                break;
            };
            if index == selected && editor.is_none() && self.notes.active.is_none() {
                rows.focus_here(0);
            }
            let targeted = editor_range.is_some_and(|range| range.contains(number));
            let in_visual = visual.as_ref().is_some_and(|range| range.contains(&index));
            let highlighted = targeted || editor.is_none() && in_visual;
            let focused = targeted
                || editor.is_none() && self.files.source_focus && (index == selected || in_visual);
            let background = widgets::selection_style(palette, focused)
                .bg
                .unwrap_or(Color::Reset);
            let annotated = line_notes
                .clone()
                .any(|(note, range)| note.marks_lines() && range.contains(number));
            let (marker, foreground) = if highlighted {
                ("▌", palette.accent)
            } else if annotated {
                ("│", palette.comment)
            } else {
                (" ", palette.muted)
            };
            let mut spans = vec![Span::styled(
                format!("{number:6}{marker}"),
                Style::default().fg(foreground).bg(background),
            )];
            if let Some(code_width) = code_width {
                spans.extend(source_spans(
                    text,
                    syntax.get(index).map_or_default(Vec::as_slice),
                    self.files.horizontal(),
                    code_width,
                    background,
                    palette,
                ));
            }
            rows.push(Line::from(spans));
            for (note, range) in line_notes.clone() {
                let (_, end) = range.bounds();
                if end == number || self.notes.active == Some(note.id) && index == selected {
                    self.project_note(&mut rows, note, width, height, palette);
                }
            }
            if index == selected
                && let Some((editor, _, _)) = line_editor
            {
                rows.push_editor(editor, width, height, palette);
            }
        }
        rows.finish()
    }
}

fn displayed_commit_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

pub(in crate::app) fn source_spans<'a>(
    text: &'a str,
    syntax: &[StyledSpan],
    horizontal: usize,
    width: usize,
    background: Color,
    palette: &Palette,
) -> Vec<Span<'a>> {
    let mut spans = Vec::new();
    if width == 0 {
        return spans;
    }
    let mut column = 0_usize;
    for (byte, ch) in text.char_indices() {
        let cells = if ch == '\t' {
            let Some(cells) = 4_usize.checked_sub(column % 4) else {
                break;
            };
            cells
        } else {
            ch.width().unwrap_or(0)
        };
        if let Some(used) = column.checked_sub(horizontal) {
            let Some(room) = width.checked_sub(used) else {
                break;
            };
            if room == 0 || cells > room {
                break;
            }
            let style = syntax
                .iter()
                .find(|span| byte >= span.start && byte < span.end)
                .map_or_else(
                    || Style::default().bg(background),
                    |span| syntax_style(span.style, background, palette),
                );
            if ch == '\t' {
                spans.push(Span::styled(" ".repeat(cells), style));
            } else if !ch.is_control()
                && let Some(fragment) = byte
                    .checked_add(ch.len_utf8())
                    .and_then(|end| text.get(byte..end))
            {
                spans.push(Span::styled(fragment, style));
            }
        }
        let Some(next) = column.checked_add(cells) else {
            break;
        };
        column = next;
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{View, tests::unopened_settings},
        highlight::SyntaxStyle,
        repository::files::Source,
    };
    use std::time::Instant;

    #[test]
    fn source_clipping_uses_columns_but_keeps_syntax_byte_offsets() {
        let source = "é\t界x\u{301}\r\n";
        let syntax = [StyledSpan {
            start: 3,
            end: 6,
            style: SyntaxStyle {
                italic: true,
                ..SyntaxStyle::default()
            },
        }];
        let palette = Palette::for_test();
        let visible = |horizontal, width| {
            source_spans(source, &syntax, horizontal, width, Color::Reset, &palette)
        };
        assert_eq!(
            visible(1, 3),
            [Span::styled("   ", Style::default().bg(Color::Reset))]
        );
        assert_eq!(visible(1, 2), []);
        assert_eq!(visible(0, 0), []);
        assert_eq!(visible(usize::MAX, 2), []);

        let spans = visible(2, 6);
        assert_eq!(
            spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<Vec<_>>(),
            ["界", "x", "\u{301}"]
        );
        assert_eq!(
            spans.first().unwrap().style,
            syntax_style(syntax.first().unwrap().style, Color::Reset, &palette)
        );
    }

    #[test]
    fn source_viewport_centers_and_clips_at_file_edges() {
        let mut app = App::new(unopened_settings(), View::Files, Instant::now());
        app.files.load(
            b"fixture".to_vec(),
            crate::repository::files::Content::Source(Source {
                lines: (1..=12).map(|number| number.to_string()).collect(),
                text: String::new(),
                snapshot: 0,
            }),
        );
        let palette = Palette::for_test();
        let rows = |app: &App, height| {
            app.source_rows(16, height, &palette)
                .iter()
                .map(|row| {
                    row.spans
                        .iter()
                        .skip(1)
                        .map(|span| span.content.as_ref())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(&app, 3), ["1", "2", "3"]);
        app.files.set_selected(6);
        assert_eq!(rows(&app, 3), ["6", "7", "8"]);
        app.files.set_selected(11);
        assert_eq!(rows(&app, 3), ["10", "11", "12"]);
        let empty: [String; 0] = [];
        assert_eq!(rows(&app, 0), empty);
        app.files.set_selected(usize::MAX);
        assert_eq!(rows(&app, 3), ["10", "11", "12"]);
    }
}
