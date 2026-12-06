use crate::app::widgets::{self, Pane, viewport_start};
use crate::app::{App, style};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

impl App {
    pub(in crate::app::history) fn draw_branches(&self, frame: &mut Frame, area: Rect) {
        let [list, detail] = widgets::columns(
            frame,
            area,
            [Constraint::Percentage(60), Constraint::Percentage(40)],
        );
        let branches = &self.history.branches.entries;
        let body = Pane::new("Branches", true)
            .detail(branches.len().to_string())
            .render(frame, list);
        let height = usize::from(body.height);
        let width = usize::from(body.width);
        let start = viewport_start(self.history.branches.selected, branches.len(), height);
        let lines = branches
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(index, branch)| {
                let mut spans = vec![
                    Span::styled(if branch.is_head { "● " } else { "  " }, style::accent()),
                    if branch.is_local {
                        Span::raw(branch.name.clone())
                    } else {
                        Span::styled(branch.name.clone(), style::muted())
                    },
                ];
                if let Some(upstream) = &branch.upstream {
                    spans.push(Span::styled(format!(" → {upstream}"), style::muted()));
                }
                widgets::list_row(spans, width, index == self.history.branches.selected)
            })
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines), body);
        let Some(branch) = branches.get(self.history.branches.selected) else {
            let body = Pane::new("Branch", false).render(frame, detail);
            frame.render_widget(Paragraph::new(widgets::empty_row("No branches")), body);
            return;
        };
        let body = Pane::new(&branch.name, false)
            .detail(if branch.is_local { "local" } else { "remote" })
            .render(frame, detail);
        let text = vec![
            Line::from(vec![
                Span::styled(
                    branch.id.chars().take(8).collect::<String>(),
                    style::muted(),
                ),
                Span::raw(" "),
                Span::raw(branch.subject.clone()),
            ]),
            Line::styled(
                branch.upstream.as_ref().map_or_else(
                    || "no upstream".into(),
                    |upstream| format!("tracks {upstream}"),
                ),
                style::muted(),
            ),
        ];
        frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), body);
    }
}
