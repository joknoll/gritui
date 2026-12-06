use crate::app::ui::{
    RenderState,
    style::Palette,
    widgets::{self, Pane},
};
use crate::app::{App, status::Focus};
use crate::paths::Tree;
use crate::repository::StatusItemType;
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::widgets::Paragraph;

impl App {
    pub(in crate::app) fn draw_status(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut RenderState,
        palette: &Palette,
    ) {
        if self.diff.fullscreen {
            self.draw_diff(frame, area, palette);
            return;
        }
        let files_percent = self.settings.status_pane_percent;
        let Some(diff_percent) = 100u16.checked_sub(files_percent) else {
            return;
        };
        let [files, diff] = widgets::columns(
            palette,
            frame,
            area,
            [
                Constraint::Percentage(files_percent),
                Constraint::Percentage(diff_percent),
            ],
        );
        let (unstaged_height, staged_height) = match self.status.focus {
            Focus::Unstaged => (67, 33),
            Focus::Staged => (33, 67),
            Focus::Diff => (50, 50),
        };
        let [unstaged, staged] = widgets::stack(
            palette,
            frame,
            files,
            [
                Constraint::Percentage(unstaged_height),
                Constraint::Percentage(staged_height),
            ],
        );
        render.measurements.unstaged_height = Some(usize::from(unstaged.height.saturating_sub(1)));
        render.measurements.staged_height = Some(usize::from(staged.height.saturating_sub(1)));
        self.draw_files(
            frame,
            unstaged,
            "Unstaged",
            &self.status.unstaged_tree,
            Focus::Unstaged,
            palette,
        );
        self.draw_files(
            frame,
            staged,
            "Staged",
            &self.status.staged_tree,
            Focus::Staged,
            palette,
        );
        self.draw_diff(frame, diff, palette);
    }

    fn draw_files(
        &self,
        frame: &mut Frame,
        area: Rect,
        title: &str,
        tree: &Tree<StatusItemType>,
        focus: Focus,
        palette: &Palette,
    ) {
        let focused = self.status.focus == focus;
        let body = Pane::new(palette, title, focused)
            .detail(tree.file_count().to_string())
            .render(frame, area);
        let lines = if tree.file_count() == 0 {
            vec![widgets::empty_row(
                palette,
                if focus == Focus::Staged {
                    "No staged changes"
                } else {
                    "Working tree clean"
                },
            )]
        } else {
            widgets::tree_lines(
                palette,
                tree,
                usize::from(body.height),
                usize::from(body.width),
                focused,
                |&status| widgets::change_letter(palette, status_marker(status)),
            )
        };
        frame.render_widget(Paragraph::new(lines), body);
    }
}

const fn status_marker(status: StatusItemType) -> char {
    match status {
        StatusItemType::New => 'A',
        StatusItemType::Modified => 'M',
        StatusItemType::Deleted => 'D',
        StatusItemType::Renamed => 'R',
        StatusItemType::Typechange => 'T',
        StatusItemType::Conflicted => 'U',
    }
}
