use crate::app::chrome::{panel_border, selection_style};
use crate::app::history::view::{fit_text, history_block};
use crate::app::{
    App, Block, Borders, Color, Frame, HistoryEntry, HistoryFocus, Line, Paragraph, Rect, Style,
    UnicodeWidthChar, Wrap, format_commit_date, viewport_start,
};

pub(in crate::app) struct CommitLayout {
    id: String,
    decorations: Vec<String>,
    width: usize,
    text: String,
    rows: Vec<std::ops::Range<usize>>,
}

impl App {
    pub(in crate::app::history) fn draw_history_diff(&self, frame: &mut Frame, area: Rect) {
        let current = self
            .history
            .entries
            .get(self.history.selected)
            .zip(self.history.tree.selected_file());
        if self.history.diff.as_ref().is_some_and(|(id, path)| {
            current.is_some_and(|(entry, file)| entry.id == *id && file.full_path_str() == path)
        }) && self.diff.is_some()
        {
            self.draw_diff(frame, area);
        } else {
            let text = if self.history.diff_request.is_some() {
                "Loading commit diff…"
            } else if self
                .history
                .entries
                .get(self.history.selected)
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
                        self.history.focus == HistoryFocus::Diff,
                    )),
                area,
            );
        }
    }

    pub(in crate::app::history) fn draw_history_commit(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut crate::app::RenderState,
    ) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(panel_border(
                self.history.detail && self.history.focus == HistoryFocus::Commit,
            ));
        let inner = block.inner(area);
        let Some(entry) = self.history.entries.get(self.history.selected) else {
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
            .is_some_and(|layout| layout.id != entry.id || layout.decorations != entry.decorations)
        {
            *cached = None;
        }
        let layout = cached.get_or_insert_with(|| CommitLayout::new(entry, width));
        if layout.width != width {
            layout.wrap(width);
        }
        let height = inner.height as usize;
        let max_scroll = layout.rows.len().saturating_sub(height);
        render.metrics.history_commit_viewport = (height, max_scroll);
        let scroll = self.history.commit_scroll.min(max_scroll);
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

    pub(in crate::app::history) fn draw_history_files(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut crate::app::RenderState,
    ) {
        let height = area.height.saturating_sub(2) as usize;
        let width = area.width.saturating_sub(2) as usize;
        render.metrics.history_tree_height = Some(height);
        let visual = self
            .history
            .tree
            .visual_selection()
            .copied()
            .unwrap_or(crate::file_tree::VisualSelection { count: 0, index: 0 });
        let start = viewport_start(visual.index, visual.count, height);
        let entry = self.history.entries.get(self.history.selected);
        let lines = self
            .history
            .tree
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
                    if selected && self.history.detail && self.history.focus == HistoryFocus::Files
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
                self.history.detail && self.history.focus == HistoryFocus::Files,
            )),
            area,
        );
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::history::view::{
        relative_age,
        tests::{app, entry, key, render},
    };
    use crate::app::{Completion, FileDiff, KeyCode, Path};

    #[test]
    fn history_details_focus_scroll_and_file_selection_survive_reentry() {
        let (_temp, mut app) = app();
        app.history.tree.select_file(Path::new("file-20.rs"));
        assert!(app.handle_history_key(key(KeyCode::Enter)));
        assert_eq!(app.history.focus, HistoryFocus::Files);
        let rendered = render(&app, 80, 24);
        assert!(rendered.contains("file-20.rs"));
        assert!(!rendered.contains("Author:"));
        assert!(app.handle_history_key(key(KeyCode::Tab)));
        assert_eq!(app.history.focus, HistoryFocus::Diff);
        assert!(app.handle_history_key(key(KeyCode::Tab)));
        assert_eq!(app.history.focus, HistoryFocus::Commit);
        let mut rendered = crate::app::RenderState::default();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| app.draw_history(frame, frame.area(), &mut rendered))
            .unwrap();
        app.metrics = rendered.metrics;
        assert!(app.handle_history_key(key(KeyCode::PageDown)));
        let scroll = app.history.commit_scroll;
        assert!(scroll > 0);
        assert!(app.handle_history_key(key(KeyCode::Esc)));
        assert_eq!(app.history.focus, HistoryFocus::Files);
        assert!(app.handle_history_key(key(KeyCode::Esc)));
        assert!(!app.history.detail);
        assert!(app.handle_history_key(key(KeyCode::Char('l'))));
        assert_eq!(
            app.history.tree.selected_file().unwrap().full_path_str(),
            "file-20.rs"
        );
        assert_eq!(app.history.commit_scroll, scroll);
        assert!(app.handle_history_key(key(KeyCode::BackTab)));
        assert_eq!(app.history.focus, HistoryFocus::Commit);
        for width in [80, 120, 160, 80] {
            render(&app, width, 24);
            assert_eq!(app.history.commit_scroll, scroll);
            assert_eq!(
                app.history.tree.selected_file().unwrap().full_path_str(),
                "file-20.rs"
            );
        }
        assert!(app.handle_history_key(key(KeyCode::BackTab)));
        assert_eq!(app.history.focus, HistoryFocus::Diff);
        app.diff_fullscreen = true;
        assert!(app.handle_history_key(key(KeyCode::Esc)));
        assert!(!app.diff_fullscreen);
        assert_eq!(app.history.focus, HistoryFocus::Diff);
    }

    #[test]
    fn history_diff_reuse_preserves_scroll_and_rejects_obsolete_completions() {
        let (_temp, mut app) = app();
        app.history.detail = true;
        assert!(app.request_history_diff());
        let request = app.history.diff_request.clone().unwrap();
        app.complete(Completion::HistoryDiff {
            generation: request.0,
            id: request.1.clone(),
            path: request.2.clone(),
            result: Ok(FileDiff::default()),
        });
        assert!(app.history.diff.is_some());
        app.diff_selected = 17;
        app.diff_horizontal = 9;
        assert!(app.request_history_diff());
        assert_eq!(app.diff_selected, 17);
        assert_eq!(app.diff_horizontal, 9);
        assert!(app.history.diff_request.is_none());
        app.history.tree.select_file(Path::new("file-01.rs"));
        assert!(app.request_history_diff());
        assert!(app.history.diff.is_none());
        assert!(app.diff.is_none());
        assert_eq!(app.diff_selected, 0);
        app.complete(Completion::HistoryDiff {
            generation: request.0,
            id: request.1,
            path: request.2,
            result: Ok(FileDiff::default()),
        });
        assert!(app.diff.is_none());
        assert_eq!(app.history.diff_request.as_ref().unwrap().2, "file-01.rs");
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
        app.history.entries[0].message = "Long commit body with useful context\n".repeat(10_000);
        app.history.detail = true;
        app.history.focus = HistoryFocus::Commit;
        let mut rendered = crate::app::RenderState::default();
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
        let visible = layout.visible_lines(app.history.commit_scroll, 22);
        assert_eq!(visible.len(), 22);
        assert!(visible.iter().all(|line| line.width() <= 78));
    }
}
