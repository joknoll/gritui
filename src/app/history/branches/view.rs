use crate::app::{App, widgets::viewport_start};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Text};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

impl App {
    pub(in crate::app::history) fn draw_branches(&self, frame: &mut Frame, area: Rect) {
        let [list, detail] =
            Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)])
                .areas(area);
        let height = list.height.saturating_sub(2) as usize;
        let start = viewport_start(
            self.history.branch_selected,
            self.history.branches.len(),
            height,
        );
        let lines = self
            .history
            .branches
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(index, branch)| {
                let kind = if branch.is_local { "local " } else { "remote" };
                let head = if branch.is_head { '*' } else { ' ' };
                let upstream = branch
                    .upstream
                    .as_ref()
                    .map_or_default(|value| format!(" → {value}"));
                let style = if index == self.history.branch_selected {
                    Style::default().bg(Color::DarkGray).fg(Color::White)
                } else {
                    Style::default().fg(if branch.is_local {
                        Color::White
                    } else {
                        Color::Blue
                    })
                };
                Line::styled(format!("{head} {kind:6} {}{upstream}", branch.name), style)
            })
            .collect::<Vec<_>>();
        frame.render_widget(
            Paragraph::new(lines).block(Block::default().title("Branches").borders(Borders::ALL)),
            list,
        );
        let text = self
            .history
            .branches
            .get(self.history.branch_selected)
            .map_or_else(
                || Text::from("No branches"),
                |branch| {
                    Text::from(vec![
                        Line::from(branch.name.clone()),
                        Line::from(format!("{}  {}", &branch.id[..8], branch.subject)),
                        Line::from(branch.upstream.as_ref().map_or_else(
                            || "No upstream".into(),
                            |upstream| format!("Upstream: {upstream}"),
                        )),
                        Line::from(""),
                        Line::from("Enter checkout  c create  r rename  d delete"),
                    ])
                },
            );
        frame.render_widget(
            Paragraph::new(text)
                .wrap(Wrap { trim: false })
                .block(Block::default().title("Branch tip").borders(Borders::ALL)),
            detail,
        );
    }
}
