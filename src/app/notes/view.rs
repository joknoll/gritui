use super::card::{note_editor_cursor_row, note_editor_lines, note_lines, note_scope};
use crate::app::{
    App, chrome,
    diff::diff_line,
    review::{Side, Target},
    view::{centered_size, viewport_start},
};
use crate::highlight::StyledSpan;
use crate::repository::{DiffLineType, FileDiff};
use ratatui::Frame;
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

impl App {
    pub(in crate::app) fn draw_note_overlays(&self, frame: &mut Frame) {
        if let Some(chooser) = &self.notes.chooser {
            let area = centered_size(
                frame.area(),
                72,
                u16::try_from(chooser.ids.len().saturating_add(4))
                    .unwrap_or(u16::MAX)
                    .min(14),
            );
            let block = Block::default()
                .title(" Choose comment · Enter select · Esc cancel ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Cyan));
            let height = block.inner(area).height as usize;
            let start = viewport_start(chooser.selected, chooser.ids.len(), height);
            let rows = chooser
                .ids
                .iter()
                .enumerate()
                .skip(start)
                .take(height)
                .filter_map(|(index, id)| {
                    self.review
                        .draft
                        .notes
                        .iter()
                        .find(|note| note.id == *id)
                        .map(|note| {
                            let preview = note
                                .text
                                .chars()
                                .take(area.width as usize * 2)
                                .take_while(|ch| *ch != '\n')
                                .map(|ch| if ch.is_control() { ' ' } else { ch })
                                .collect::<String>();
                            Line::styled(
                                format!("{} · {preview}", note_scope(&note.target)),
                                if index == chooser.selected {
                                    chrome::selection_style(true)
                                } else {
                                    Style::default()
                                },
                            )
                        })
                })
                .collect::<Vec<_>>();
            frame.render_widget(Clear, area);
            frame.render_widget(Paragraph::new(rows).block(block), area);
        }
        if self
            .notes
            .editor
            .as_ref()
            .is_some_and(|editor| editor.discard_confirmation)
        {
            Self::draw_confirmation_prompt(
                frame,
                "Discard comment changes",
                "Discard unsaved comment changes?",
            );
        }
    }
}

/// Keep only viewport rows around the selected code row or the text cursor.
/// Callers project at most two screens of code before adding local annotations.
pub(in crate::app) fn projected_rows(
    mut rows: Vec<Line<'_>>,
    focus: usize,
    height: usize,
) -> Vec<Line<'_>> {
    if height == 0 {
        return Vec::new();
    }
    let start = viewport_start(focus, rows.len(), height);
    rows.drain(..start);
    rows.truncate(height);
    rows
}

pub(in crate::app) struct RowProjection<'a> {
    pub(super) rows: Vec<Line<'a>>,
    focus: Option<usize>,
    height: usize,
}

impl<'a> RowProjection<'a> {
    pub(in crate::app) fn new(height: usize) -> Self {
        Self {
            rows: Vec::new(),
            focus: None,
            height,
        }
    }
    pub(in crate::app) fn focus_here(&mut self, offset: usize) {
        self.focus = Some(self.rows.len() + offset);
    }
    pub(in crate::app) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    pub(in crate::app) fn push(&mut self, line: Line<'a>) {
        self.extend([line]);
    }
    pub(in crate::app) fn extend(&mut self, lines: impl IntoIterator<Item = Line<'a>>) {
        for line in lines {
            self.rows.push(line);
            let start = self.focus.map_or_else(
                || self.rows.len().saturating_sub(self.height),
                |focus| viewport_start(focus, self.rows.len(), self.height),
            );
            if start > 0 {
                self.rows.drain(..start);
                self.focus = self.focus.map(|focus| focus.saturating_sub(start));
            }
            // Before a pending focus row arrives, keep its preceding context. Once
            // it is present no later rows beyond the viewport need to be retained.
            if self.focus.is_some_and(|focus| focus < self.rows.len()) {
                self.rows.truncate(self.height);
            }
        }
    }
    pub(in crate::app) fn finish(self) -> Vec<Line<'a>> {
        projected_rows(self.rows, self.focus.unwrap_or(0), self.height)
    }
}

#[derive(Clone, Copy)]
pub(in crate::app) struct DiffProjection<'a, 'p> {
    pub(in crate::app) diff: &'a FileDiff,
    pub(in crate::app) path: &'p str,
    pub(in crate::app) syntax: &'a [Vec<StyledSpan>],
    pub(in crate::app) emphasis: &'a [Vec<(usize, usize)>],
    pub(in crate::app) selected: usize,
    pub(in crate::app) horizontal: usize,
    pub(in crate::app) visual: Option<usize>,
    pub(in crate::app) focused: bool,
    pub(in crate::app) width: usize,
    pub(in crate::app) height: usize,
}

impl App {
    pub(in crate::app) fn annotated_diff_rows<'a>(
        &'a self,
        projection: DiffProjection<'a, '_>,
    ) -> Vec<Line<'a>> {
        let DiffProjection {
            diff,
            path,
            syntax,
            emphasis,
            selected,
            horizontal,
            visual,
            focused,
            width,
            height,
        } = projection;
        let start = selected.saturating_sub(height);
        let end = selected.saturating_add(height).saturating_add(1);
        let mut rows = RowProjection::new(height);
        let editing = self.notes.editor.is_some();
        let mut editor_projected = false;
        for note in &self.review.draft.notes {
            if matches!(&note.target, Target::File { path: target } if target == path) {
                if self.notes.active == Some(note.id) && !editing {
                    rows.focus_here(0);
                }
                if self
                    .notes
                    .editor
                    .as_ref()
                    .is_none_or(|editor| editor.id != Some(note.id))
                {
                    rows.extend(note_lines(note, width, height));
                }
            }
        }
        if let Some(editor) = &self.notes.editor
            && matches!(&editor.target, Target::File { path: target } if target == path)
        {
            rows.focus_here(note_editor_cursor_row(editor, width, height));
            rows.extend(note_editor_lines(editor, width, height));
            editor_projected = true;
        }
        let mut index = 0;
        for hunk in &diff.hunks {
            for line in &hunk.lines {
                if index >= start && index < end {
                    if index == selected && !editing && self.notes.active.is_none() {
                        rows.focus_here(0);
                    }
                    let side = if line.line_type == DiffLineType::Delete {
                        Side::Old
                    } else {
                        Side::New
                    };
                    let number = if side == Side::Old {
                        line.position.old_lineno
                    } else {
                        line.position.new_lineno
                    };
                    let editor_targeted =
                        self.notes
                            .editor
                            .as_ref()
                            .is_some_and(|editor| match &editor.target {
                                Target::Lines {
                                    path: target,
                                    side: target_side,
                                    start,
                                    end,
                                } => {
                                    target == path
                                        && *target_side == side
                                        && number.is_some_and(|number| {
                                            number >= *start && number <= *end
                                        })
                                }
                                Target::Hunk {
                                    path: target,
                                    header,
                                } => target == path && *header == hunk.header_hash,
                                _ => false,
                            });
                    let active = editor_targeted
                        || !editing
                            && focused
                            && (index == selected
                                || visual.is_some_and(|anchor| {
                                    index >= anchor.min(selected) && index <= anchor.max(selected)
                                }));
                    let mut row = diff_line(
                        line,
                        syntax.get(index).map_or_default(Vec::as_slice),
                        emphasis.get(index).map_or_default(Vec::as_slice),
                        width,
                        horizontal,
                        active,
                    );
                    let annotated = self.review.draft.notes.iter().any(|note| !note.stale && matches!(&note.target,
                        Target::Lines { path: target, side: note_side, start, end } if target == path && *note_side == side && number.is_some_and(|n| n >= *start && n <= *end)));
                    let selected_range = !editing && active && visual.is_some();
                    if (annotated || editor_targeted || selected_range)
                        && let Some(gutter) = row.spans.first_mut()
                    {
                        let mut text = gutter.content.to_string();
                        if text.ends_with(' ') {
                            text.pop();
                            text.push(if editor_targeted || selected_range {
                                '▌'
                            } else {
                                '│'
                            });
                        }
                        gutter.content = text.into();
                        gutter.style = gutter.style.fg(if editor_targeted || selected_range {
                            Color::Cyan
                        } else {
                            Color::Yellow
                        });
                    }
                    rows.push(row);
                    for note in &self.review.draft.notes {
                        let here = match &note.target {
                            Target::Hunk {
                                path: target,
                                header,
                            } => {
                                target == path
                                    && *header == hunk.header_hash
                                    && (line.line_type == DiffLineType::Header || index == start)
                            }
                            Target::Lines {
                                path: target,
                                side: note_side,
                                end,
                                ..
                            } => target == path && *note_side == side && Some(*end) == number,
                            _ => false,
                        };
                        if here
                            || self.notes.active == Some(note.id)
                                && index == selected
                                && matches!(&note.target, Target::Hunk { path: target, .. } | Target::Lines { path: target, .. } if target == path)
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
                                rows.extend(note_lines(note, width, height));
                            }
                        }
                    }
                    if let Some(editor) = &self.notes.editor {
                        let here = match &editor.target {
                            Target::Hunk { path: target, .. }
                            | Target::Lines { path: target, .. } => {
                                target == path && index == selected
                            }
                            _ => false,
                        };
                        if here {
                            rows.focus_here(note_editor_cursor_row(editor, width, height));
                            rows.extend(note_editor_lines(editor, width, height));
                            editor_projected = true;
                        }
                    }
                }
                index += 1;
                if index >= end {
                    break;
                }
            }
            if index >= end {
                break;
            }
        }
        if !editor_projected
            && let Some(editor) = &self.notes.editor
            && matches!(&editor.target, Target::File { path: target } | Target::Hunk { path: target, .. } | Target::Lines { path: target, .. } if target == path)
        {
            rows.focus_here(note_editor_cursor_row(editor, width, height));
            rows.extend(note_editor_lines(editor, width, height));
        }
        if rows.is_empty() {
            rows.push(Line::styled(
                "No textual diff · C add file comment",
                Style::default().fg(Color::DarkGray),
            ));
        }
        rows.finish()
    }
}
