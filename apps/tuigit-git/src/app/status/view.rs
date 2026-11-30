use crate::app::{
    App, Block, Borders, Color, Constraint, Direction, FileTree, Focus, Frame, Layout, Line,
    Paragraph, Rect, RenderState, StatusItem, StatusItemType, Style, UnicodeWidthStr, chrome,
    status_color, status_marker, viewport_start,
};
impl App {
    pub(in crate::app) fn draw_status(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut RenderState,
    ) {
        if self.diff_fullscreen {
            self.draw_diff(frame, area);
            return;
        }
        let [files, diff] = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(self.status_pane_percent),
                Constraint::Percentage(100 - self.status_pane_percent),
            ])
            .areas(area);
        let (unstaged_height, staged_height) = match self.status.focus {
            Focus::Unstaged => (67, 33),
            Focus::Staged => (33, 67),
            Focus::Diff => (50, 50),
        };
        let [unstaged, staged] = Layout::vertical([
            Constraint::Percentage(unstaged_height),
            Constraint::Percentage(staged_height),
        ])
        .areas(files);
        render.metrics.unstaged_height = Some(usize::from(unstaged.height.saturating_sub(2)));
        render.metrics.staged_height = Some(usize::from(staged.height.saturating_sub(2)));
        self.draw_files(
            frame,
            unstaged,
            "Unstaged",
            &self.status.unstaged,
            &self.status.unstaged_tree,
            Focus::Unstaged,
        );
        self.draw_files(
            frame,
            staged,
            "Staged",
            &self.status.staged,
            &self.status.staged_tree,
            Focus::Staged,
        );
        self.draw_diff(frame, diff);
    }

    fn draw_files(
        &self,
        frame: &mut Frame,
        area: Rect,
        title: &str,
        items: &[StatusItem],
        tree: &FileTree,
        focus: Focus,
    ) {
        let height = area.height.saturating_sub(2) as usize;
        let width = area.width.saturating_sub(2) as usize;
        let visual = tree
            .visual_selection()
            .copied()
            .unwrap_or(crate::file_tree::VisualSelection { count: 0, index: 0 });
        let start = viewport_start(visual.index, visual.count, height);
        let lines = tree
            .iterate(start, height)
            .map(|(entry, selected)| {
                let info = entry.info();
                let indent = "  ".repeat(info.indent() as usize);
                let active = self.status.focus == focus && selected;
                let label = if info.full_path_str() == info.path_str() {
                    crate::repository::status_path_label(info.path_str())
                } else {
                    std::borrow::Cow::Borrowed(info.path_str())
                };
                let status = (!entry.kind().is_path()).then(|| {
                    items
                        .iter()
                        .find(|item| item.path == info.full_path_str())
                        .map_or(StatusItemType::Modified, |item| item.status)
                });
                let style = if active {
                    chrome::selection_style(true)
                } else {
                    Style::default().fg(status.map_or(Color::White, status_color))
                };
                let mut text = status.map_or_else(
                    || {
                        format!(
                            "  {indent}{}{}",
                            if entry.kind().is_path_collapsed() {
                                '▸'
                            } else {
                                '▾'
                            },
                            label
                        )
                    },
                    |status| format!("{} {indent}{label}", status_marker(status)),
                );
                text = chrome::fit(&text, width);
                if active {
                    text.push_str(
                        &" ".repeat(width.saturating_sub(UnicodeWidthStr::width(text.as_str()))),
                    );
                }
                Line::styled(text, style)
            })
            .collect::<Vec<_>>();
        let skipped = if focus == Focus::Unstaged {
            self.status.skipped_clean_filters
        } else {
            0
        };
        let title = if skipped == 0 {
            format!(" {title} · {} ", items.len())
        } else {
            format!(" {title} · {} · {skipped} skipped ", items.len())
        };
        let lines = if items.is_empty() {
            vec![Line::styled(
                if focus == Focus::Staged {
                    "No staged changes"
                } else if skipped != 0 {
                    "Status incomplete: clean filter failed"
                } else {
                    "Working tree clean"
                },
                Style::default().fg(Color::DarkGray),
            )]
        } else {
            lines
        };
        frame.render_widget(
            Paragraph::new(lines).block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_style(chrome::panel_border(self.status.focus == focus)),
            ),
            area,
        );
    }
}
