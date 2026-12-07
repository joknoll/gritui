use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::app::{
    App,
    history::BranchPreviewContent,
    ui::{
        RenderState,
        diff::diff_line,
        style::Palette,
        widgets::{self, Pane, viewport_start},
    },
};
use crate::paths::stored_path_label;
use crate::repository::path::short_commit;

impl App {
    pub(super) fn draw_branch_review(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut RenderState,
        palette: &Palette,
    ) {
        let review = &self.history.branch_review;
        let base = review
            .base
            .strip_prefix("refs/heads/")
            .or_else(|| review.base.strip_prefix("refs/remotes/"))
            .unwrap_or(&review.base);
        let head = review.bounds.as_ref().map_or_else(
            || {
                if self.status.head.is_empty() {
                    "HEAD"
                } else {
                    self.status.head.as_str()
                }
            },
            |bounds| bounds.head_name.as_str(),
        );
        let [title, body] = Layout::vertical([
            Constraint::Length(1 + u16::from(review.bounds.is_some())),
            Constraint::Min(0),
        ])
        .areas(area);
        let width = usize::from(title.width);
        let comparison = widgets::fit(&format!("{head} against {base}"), width.saturating_sub(9));
        let mut lines = vec![widgets::heading(palette, "Compare", &comparison)];
        if let Some(bounds) = &review.bounds {
            let status = if review.refreshing() {
                " · Refreshing…"
            } else {
                ""
            };
            let range = format!(
                "Merge base {} → HEAD {}{status}",
                short_commit(&bounds.merge_base),
                short_commit(&bounds.head_tip),
            );
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    widgets::fit(&range, width.saturating_sub(2)),
                    palette.muted(),
                ),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), title);

        if review.bounds.is_none() {
            let message = review.error.as_deref().unwrap_or("Loading comparison…");
            frame.render_widget(Paragraph::new(widgets::empty_row(palette, message)), body);
            return;
        }

        if body.width >= 80 {
            let [tree, diff] = widgets::columns(
                palette,
                frame,
                body,
                [Constraint::Percentage(35), Constraint::Percentage(65)],
            );
            self.draw_branch_review_files(frame, tree, render, palette);
            self.draw_branch_review_diff(frame, diff, palette);
        } else if review.diff_focus {
            self.draw_branch_review_diff(frame, body, palette);
        } else {
            self.draw_branch_review_files(frame, body, render, palette);
        }
    }

    fn draw_branch_review_files(
        &self,
        frame: &mut Frame,
        area: Rect,
        render: &mut RenderState,
        palette: &Palette,
    ) {
        let review = &self.history.branch_review;
        let count = review.tree.file_count();
        let mut pane = Pane::new(palette, "Changed files", !review.diff_focus);
        if count > 0 {
            pane = pane.detail(format!("{}/{} viewed", review.viewed_count(), count));
        }
        let body = pane.render(frame, area);
        let height = usize::from(body.height);
        render.measurements.history_tree_height = Some(height);
        let rows = if count == 0 {
            vec![widgets::empty_row(
                palette,
                "No changes since the merge base",
            )]
        } else {
            widgets::tree_lines(
                palette,
                &review.tree,
                height,
                usize::from(body.width),
                !review.diff_focus,
                |file| {
                    if review.is_viewed(file) {
                        Span::styled(format!("✓ {}", file.status()), palette.muted())
                    } else {
                        let mut mark = widgets::change_letter(palette, file.status());
                        mark.content = format!("  {}", file.status()).into();
                        mark
                    }
                },
            )
        };
        frame.render_widget(Paragraph::new(rows), body);
    }

    fn draw_branch_review_diff(&self, frame: &mut Frame, area: Rect, palette: &Palette) {
        let review = &self.history.branch_review;
        let selected = review.tree.selected_file();
        let path = selected.map(|(_, file)| stored_path_label(file.path()));
        let title = path.as_deref().unwrap_or("Diff");
        let body = Pane::new(palette, title, review.diff_focus).render(frame, area);
        let Some(preview) = review.preview.as_ref() else {
            let text = if selected.is_some() {
                "Loading diff…"
            } else {
                "No file selected"
            };
            frame.render_widget(Paragraph::new(widgets::empty_row(palette, text)), body);
            return;
        };
        let rows = match &preview.content {
            BranchPreviewContent::Loading => vec![widgets::empty_row(palette, "Loading diff…")],
            BranchPreviewContent::Failed(error) => vec![widgets::empty_row(palette, error)],
            BranchPreviewContent::Loaded(loaded) if loaded.diff.lines == 0 => {
                vec![widgets::empty_row(palette, "No text diff")]
            }
            BranchPreviewContent::Loaded(loaded) => {
                let height = usize::from(body.height);
                let start = viewport_start(preview.selected, loaded.diff.lines, height);
                loaded
                    .diff
                    .diff_lines()
                    .enumerate()
                    .skip(start)
                    .take(height)
                    .map(|(index, line)| {
                        diff_line(
                            line,
                            loaded.syntax.get(index).map_or_default(Vec::as_slice),
                            loaded.emphasis.get(index).map_or_default(Vec::as_slice),
                            usize::from(body.width),
                            preview.horizontal,
                            review.diff_focus && index == preview.selected,
                            palette,
                        )
                    })
                    .collect()
            }
        };
        frame.render_widget(Paragraph::new(rows), body);
    }
}
