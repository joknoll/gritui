pub(in crate::app) mod card;
use self::card::{note_editor_projection, note_lines, note_scope};
use crate::app::notes::{NoteAction, NoteChooser, NoteEditor};
use crate::app::review::Note;
use crate::app::review::line_anchor;
use crate::app::{
    App,
    review::Target,
    ui::{
        diff::diff_line,
        style::Palette,
        widgets::{self, viewport_start},
    },
};
use crate::highlight::StyledSpan;
use crate::repository::FileDiff;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;
use unicode_width::UnicodeWidthStr;

impl App {
    /// The comment chooser: which comment `e`, `E` or `dd` acts on when several match.
    pub(in crate::app) fn draw_note_chooser(
        &self,
        frame: &mut Frame,
        area: Rect,
        chooser: &NoteChooser,
        palette: &Palette,
    ) {
        let verb = match chooser.action {
            NoteAction::Edit => "edit",
            NoteAction::External => "edit in your editor",
            NoteAction::Delete => "delete",
        };
        let width = widgets::sheet_width(area);
        let height = usize::from(area.height.saturating_sub(4)).clamp(1, 9);
        let start = viewport_start(chooser.selected, chooser.ids.len(), height);
        let mut body = vec![Line::raw("")];
        body.extend(
            chooser
                .ids
                .iter()
                .enumerate()
                .skip(start)
                .take(height)
                .filter_map(|(index, id)| {
                    let note = self.review.notes().iter().find(|note| note.id == *id)?;
                    let scope = note_scope(&note.target);
                    let preview = note.text.lines().next().unwrap_or_default();
                    let preview = widgets::fit(
                        preview,
                        width.saturating_sub(7).saturating_sub(scope.width()),
                    );
                    Some(widgets::choice(
                        palette,
                        index,
                        &scope,
                        &preview,
                        index == chooser.selected,
                    ))
                }),
        );
        widgets::sheet(
            palette,
            frame,
            area,
            widgets::heading(palette, "Choose a comment", &format!("to {verb}")),
            body,
        );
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
    pub(in crate::app) rows: Vec<Line<'a>>,
    focus: Option<usize>,
    height: usize,
}

impl<'a> RowProjection<'a> {
    pub(in crate::app) const fn new(height: usize) -> Self {
        Self {
            rows: Vec::new(),
            focus: None,
            height,
        }
    }
    pub(in crate::app) const fn focus_here(&mut self, offset: usize) {
        self.focus = self.rows.len().checked_add(offset);
    }
    pub(in crate::app) const fn is_empty(&self) -> bool {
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
    /// Adds the note editor and keeps its cursor row in view.
    pub(in crate::app) fn push_editor(
        &mut self,
        editor: &NoteEditor,
        width: usize,
        height: usize,
        palette: &Palette,
    ) {
        let (lines, cursor_row) = note_editor_projection(editor, width, height, palette);
        self.focus_here(cursor_row);
        self.extend(lines);
    }
    pub(in crate::app) fn finish(self) -> Vec<Line<'a>> {
        projected_rows(self.rows, self.focus.unwrap_or(0), self.height)
    }
}

#[derive(Clone, Copy)]
pub(in crate::app) struct DiffProjection<'a, 'p> {
    pub(in crate::app) diff: &'a FileDiff,
    pub(in crate::app) path: &'p crate::app::review::ReviewPath,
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
        palette: &Palette,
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
        let editor = self.foreground.note_editor();
        let in_diff = |target: &Target| target.diff_path() == Some(path);
        let is_file = |target: &Target| matches!(target, Target::File { .. });
        for note in self.review.notes() {
            if in_diff(&note.target) && is_file(&note.target) {
                self.project_note(&mut rows, note, width, height, palette);
            }
        }
        // A file comment's editor sits above the diff, any other at the selected line.
        let mut editor_projected = editor
            .filter(|editor| in_diff(&editor.target) && is_file(&editor.target))
            .is_some_and(|editor| {
                rows.push_editor(editor, width, height, palette);
                true
            });
        for (index, line) in diff.diff_lines().enumerate().take(end).skip(start) {
            if index == selected && editor.is_none() && self.notes.active.is_none() {
                rows.focus_here(0);
            }
            let (side, number) = line_anchor(line);
            let covers = |target: &Target| in_diff(target) && target.covers(side, number);
            let editor_targeted = editor.is_some_and(|editor| covers(&editor.target));
            let in_visual = visual.is_some_and(|anchor| {
                (anchor.min(selected)..=anchor.max(selected)).contains(&index)
            });
            let active =
                editor_targeted || editor.is_none() && focused && (index == selected || in_visual);
            let marked = editor_targeted || editor.is_none() && focused && in_visual;
            let mut row = diff_line(
                line,
                syntax.get(index).map_or_default(Vec::as_slice),
                emphasis.get(index).map_or_default(Vec::as_slice),
                width,
                horizontal,
                active,
                palette,
            );
            let annotated = self
                .review
                .notes()
                .iter()
                .any(|note| note.marks_lines() && covers(&note.target));
            if (annotated || marked)
                && let Some(gutter) = row.spans.first_mut()
            {
                let (mark, color) = if marked {
                    ('▌', palette.accent)
                } else {
                    ('│', palette.comment)
                };
                let mut text = gutter.content.to_string();
                if text.ends_with(' ') {
                    text.pop();
                    text.push(mark);
                }
                gutter.content = text.into();
                gutter.style = gutter.style.fg(color);
            }
            rows.push(row);
            for note in self.review.notes() {
                // A card follows its range's last line.
                let placed = match &note.target {
                    Target::Lines { lines, .. } => {
                        let (end_side, range) = lines.location();
                        (end_side, Some(range.bounds().1)) == (side, number)
                    }
                    Target::File { .. }
                    | Target::SourceFile { .. }
                    | Target::SourceLines { .. } => continue,
                };
                if in_diff(&note.target)
                    && (placed || self.notes.active == Some(note.id) && index == selected)
                {
                    self.project_note(&mut rows, note, width, height, palette);
                }
            }
            if index == selected
                && !editor_projected
                && let Some(editor) = editor
                && in_diff(&editor.target)
            {
                rows.push_editor(editor, width, height, palette);
                editor_projected = true;
            }
        }
        if !editor_projected
            && let Some(editor) = editor
            && in_diff(&editor.target)
        {
            rows.push_editor(editor, width, height, palette);
        }
        if rows.is_empty() {
            rows.push(Line::styled(
                "No textual diff · C add file comment",
                palette.muted(),
            ));
        }
        rows.finish()
    }
}

impl App {
    /// Adds a note's card, focused when it is the active note; a note being edited shows as the editor instead.
    pub(in crate::app) fn project_note(
        &self,
        rows: &mut RowProjection<'_>,
        note: &Note,
        width: usize,
        height: usize,
        palette: &Palette,
    ) {
        let editing = self.foreground.note_editor();
        if self.notes.active == Some(note.id) && editing.is_none() {
            rows.focus_here(0);
        }
        if editing.is_none_or(|editor| editor.id != Some(note.id)) {
            rows.extend(note_lines(note, width, height, palette));
        }
    }
}
