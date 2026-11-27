use super::source_line;
use super::{
    Anchor, App, Block, Borders, Clear, Color, DiffLineType, FileDiff, Focus, Frame, HistoryFocus,
    HunkDirection, KeyCode, KeyEvent, KeyModifiers, Line, NoteEditor, Paragraph, Side, Style,
    StyledSpan, Target, UnicodeWidthChar, UnicodeWidthStr, View, centered_size, chrome, diff_line,
    note_editor_cursor_row, note_editor_lines, note_lines, note_scope, review, viewport_start,
};
use crate::files::{Content, Mode};

#[derive(Clone, Copy)]
pub(super) enum NoteAction {
    Edit,
    External,
    Delete,
}

pub(super) struct NoteChooser {
    ids: Vec<u64>,
    selected: usize,
    action: NoteAction,
}

impl NoteEditor {
    pub(super) fn new(
        id: Option<u64>,
        target: Target,
        anchor: Option<Anchor>,
        text: String,
    ) -> Self {
        Self {
            id,
            target,
            anchor,
            cursor: text.len(),
            original: text.clone(),
            text,
            error: None,
            discard_confirmation: false,
        }
    }

    pub(super) fn dirty(&self) -> bool {
        self.text != self.original
    }

    fn insert(&mut self, text: &str) {
        self.cursor = self.cursor.min(self.text.len());
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
        self.error = None;
    }

    fn line_start(&self) -> usize {
        self.text[..self.cursor]
            .rfind('\n')
            .map_or(0, |index| index + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |index| self.cursor + index)
    }

    fn move_vertical(&mut self, down: bool) {
        let start = self.line_start();
        let column = self.text[start..self.cursor].width();
        let range = if down {
            let end = self.line_end();
            if end == self.text.len() {
                return;
            }
            let next = end + 1;
            next..self.text[next..]
                .find('\n')
                .map_or(self.text.len(), |offset| next + offset)
        } else {
            if start == 0 {
                return;
            }
            let end = start - 1;
            self.text[..end].rfind('\n').map_or(0, |index| index + 1)..end
        };
        let mut width = 0;
        self.cursor = range.start;
        for (index, ch) in self.text[range.clone()].char_indices() {
            let next_width = width + ch.width().unwrap_or(0);
            if next_width > column {
                break;
            }
            width = next_width;
            self.cursor = range.start + index + ch.len_utf8();
        }
    }

    pub(super) fn input(&mut self, key: KeyEvent) -> bool {
        self.cursor = self.cursor.min(self.text.len());
        match key.code {
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.insert(&ch.to_string());
            }
            KeyCode::Enter => self.insert("\n"),
            KeyCode::Tab => self.insert("    "),
            KeyCode::Left => {
                self.cursor = self.text[..self.cursor]
                    .char_indices()
                    .next_back()
                    .map_or(0, |(index, _)| index);
            }
            KeyCode::Right => {
                self.cursor += self.text[self.cursor..]
                    .chars()
                    .next()
                    .map_or(0, char::len_utf8);
            }
            KeyCode::Home => self.cursor = self.line_start(),
            KeyCode::End => self.cursor = self.line_end(),
            KeyCode::Up => self.move_vertical(false),
            KeyCode::Down => self.move_vertical(true),
            KeyCode::Backspace => {
                if let Some((start, _)) = self.text[..self.cursor].char_indices().next_back() {
                    self.text.replace_range(start..self.cursor, "");
                    self.cursor = start;
                }
            }
            KeyCode::Delete => {
                if let Some(ch) = self.text[self.cursor..].chars().next() {
                    self.text
                        .replace_range(self.cursor..self.cursor + ch.len_utf8(), "");
                }
            }
            _ => return false,
        }
        self.error = None;
        true
    }
}

impl App {
    pub(super) fn paste_note(&mut self, text: &str) -> bool {
        let Some(editor) = &mut self.note_editor else {
            return false;
        };
        if editor.discard_confirmation {
            return false;
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = text
            .chars()
            .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
            .collect::<String>();
        editor.insert(&text);
        true
    }

    pub(super) fn handle_note_shortcut(&mut self, key: KeyEvent) -> Option<bool> {
        let note_context = match self.view {
            View::Status => true,
            View::History => {
                self.history_detail
                    && !self.history_branches
                    && self.history_focus == HistoryFocus::Diff
            }
            View::Files => {
                self.files.request.mode == Mode::Source
                    || self.files.request.mode == Mode::History && self.files.source_focus
            }
            View::Worktrees => false,
        };
        let delete = std::mem::take(&mut self.pending_note_delete);
        if delete && self.message.as_deref() == Some("d again to delete comment") {
            self.message = None;
        }
        let direction = self.pending_note_navigation.take();
        if !note_context {
            self.active_note = None;
            if direction.is_some() {
                return Some(true);
            }
            return None;
        }
        if let Some(direction) = direction {
            if key.code == KeyCode::Char('n') && key.modifiers.is_empty() {
                return Some(self.navigate_note(direction));
            }
            if key.code == KeyCode::Char('c') && key.modifiers.is_empty() {
                return Some(self.navigate_note_hunk(direction));
            }
            if key.code == KeyCode::Char('p') && key.modifiers.is_empty() {
                return Some(self.navigate_paragraph(direction));
            }
            // Unknown suffixes are cancelled, never interpreted as commands
            // such as Enter (stage) or p (push).
            return Some(true);
        }
        if key.code == KeyCode::Char('d') && key.modifiers.is_empty() {
            if delete {
                return Some(self.choose_note(NoteAction::Delete));
            }
            self.pending_note_delete = true;
            self.message = Some("d again to delete comment".into());
            return Some(true);
        }
        let content_focus = self.view == View::Status && self.focus == Focus::Diff
            || self.view == View::History
            || self.view == View::Files && self.files.source_focus;
        if content_focus && matches!(key.code, KeyCode::Char('[' | ']')) {
            self.pending_note_navigation = Some(if key.code == KeyCode::Char('[') {
                HunkDirection::Previous
            } else {
                HunkDirection::Next
            });
            return Some(true);
        }
        if !matches!(key.code, KeyCode::Char('e' | 'E')) {
            self.active_note = None;
        }
        None
    }

    fn note_matches_location(&self, note: &review::Note) -> bool {
        if self.view == View::Files {
            if self.files.request.mode == Mode::Source {
                return matches!(&note.target, Target::Source { path, range }
                    if Some(path) == self.files.path.as_ref() && range.is_none_or(|(start, end)|
                        self.files.source_focus && (source_line(self.files.selected)) >= start && (source_line(self.files.selected)) <= end));
            }
            if self.files.request.mode != Mode::History || !self.files.source_focus {
                return false;
            }
        }
        let Some(current_path) = self.review_diff_path() else {
            return false;
        };
        match &note.target {
            Target::Source { .. } => false,
            Target::File { path } => path == &current_path,
            Target::Hunk { path, header } => {
                path == &current_path
                    && self.selected_review_line().is_some_and(|(_, index)| {
                        self.review_diff()
                            .is_some_and(|diff| diff.hunks[index].header_hash == *header)
                    })
            }
            Target::Lines {
                path,
                side,
                start,
                end,
            } => {
                path == &current_path
                    && self.selected_review_line().is_some_and(|(line, _)| {
                        let line_side = if line.line_type == DiffLineType::Delete {
                            Side::Old
                        } else {
                            Side::New
                        };
                        let number = if *side == Side::Old {
                            line.position.old_lineno
                        } else {
                            line.position.new_lineno
                        };
                        *side == line_side
                            && number.is_some_and(|number| number >= *start && number <= *end)
                    })
            }
        }
    }

    pub(super) fn matching_note_ids(&self) -> Vec<u64> {
        let mut ids = self
            .review
            .draft
            .notes
            .iter()
            .filter(|note| self.note_matches_location(note))
            .map(|note| note.id)
            .collect::<Vec<_>>();
        if let Some(active) = self.active_note
            && !ids.contains(&active)
            && self.note_positions().iter().any(|(_, id)| *id == active)
        {
            ids.push(active);
        }
        ids
    }

    pub(super) fn choose_note(&mut self, action: NoteAction) -> bool {
        let ids = self.matching_note_ids();
        if ids.is_empty() {
            return false;
        }
        if let Some(id) = self
            .active_note
            .filter(|id| ids.contains(id))
            .or_else(|| (ids.len() == 1).then(|| ids[0]))
        {
            return self.apply_note_action(id, action);
        }
        self.note_chooser = Some(NoteChooser {
            ids,
            selected: 0,
            action,
        });
        true
    }

    fn apply_note_action(&mut self, id: u64, action: NoteAction) -> bool {
        if matches!(action, NoteAction::Delete) {
            self.review.delete(id);
            self.active_note = None;
            self.message = Some("Comment deleted · u undo".into());
            return true;
        }
        let Some(note) = self.review.draft.notes.iter().find(|note| note.id == id) else {
            return false;
        };
        self.note_editor = Some(NoteEditor::new(
            Some(id),
            note.target.clone(),
            note.anchor.clone(),
            note.text.clone(),
        ));
        if let Some((index, _)) = self
            .note_positions()
            .into_iter()
            .find(|(_, note)| *note == id)
        {
            if self.view == View::Files {
                self.files.selected = index;
            } else {
                self.diff_selected = index;
            }
        }
        if matches!(action, NoteAction::External) {
            self.run_note_external_editor();
        }
        true
    }

    pub(super) fn run_note_external_editor(&mut self) {
        let Some(command) = self.external_editor.clone() else {
            self.message = Some("no editor configured; set editor, $VISUAL, or $EDITOR".into());
            return;
        };
        let Some(editor) = &mut self.note_editor else {
            return;
        };
        match crate::terminal::edit_text(&command, &editor.text) {
            Ok(text) => {
                editor.cursor = text.len();
                editor.text = text;
                editor.error = None;
            }
            Err(error) => editor.error = Some(format!("External editor failed: {error:#}")),
        }
    }

    pub(super) fn handle_note_chooser_key(&mut self, key: KeyEvent) -> bool {
        let chooser = self.note_chooser.as_mut().expect("chooser is open");
        match key.code {
            KeyCode::Esc => self.note_chooser = None,
            KeyCode::Up | KeyCode::Char('k') => {
                chooser.selected = chooser.selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                chooser.selected = (chooser.selected + 1).min(chooser.ids.len().saturating_sub(1));
            }
            KeyCode::Enter => {
                let chooser = self.note_chooser.take().expect("chooser is open");
                return self.apply_note_action(chooser.ids[chooser.selected], chooser.action);
            }
            _ => return false,
        }
        true
    }

    pub(super) fn draw_note_overlays(&self, frame: &mut Frame) {
        if let Some(chooser) = &self.note_chooser {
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
            .note_editor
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

    fn note_positions(&self) -> Vec<(usize, u64)> {
        if self.view == View::Files && self.files.request.mode == Mode::Source {
            return self
                .review
                .draft
                .notes
                .iter()
                .filter_map(|note| match &note.target {
                    Target::Source { path, range } if Some(path) == self.files.path.as_ref() => {
                        Some((
                            range
                                .map_or(0, |(_, end)| end.saturating_sub(1) as usize)
                                .min(self.files.len().saturating_sub(1)),
                            note.id,
                        ))
                    }
                    _ => None,
                })
                .collect();
        }
        let (path, diff) = if self.view == View::Files {
            let Content::History(entries) = &self.files.content else {
                return Vec::new();
            };
            let Some(entry) = entries.get(self.files.history_selected) else {
                return Vec::new();
            };
            let Some(path) = &self.files.path else {
                return Vec::new();
            };
            (
                format!("{}:{path}", entry.id),
                self.files.history_diff.as_ref(),
            )
        } else {
            let Some(key) = &self.diff_key else {
                return Vec::new();
            };
            (key.path.clone(), self.diff.as_ref())
        };
        let Some(diff) = diff else {
            return self
                .review
                .draft
                .notes
                .iter()
                .filter_map(|note| match &note.target {
                    Target::File { path: target }
                    | Target::Hunk { path: target, .. }
                    | Target::Lines { path: target, .. }
                        if target == &path =>
                    {
                        Some((0, note.id))
                    }
                    _ => None,
                })
                .collect();
        };
        self.review
            .draft
            .notes
            .iter()
            .filter_map(|note| {
                let mut index = 0;
                for hunk in &diff.hunks {
                    for line in &hunk.lines {
                        let matches = match &note.target {
                            Target::File { path: target } => target == &path,
                            Target::Hunk {
                                path: target,
                                header,
                            } => target == &path && *header == hunk.header_hash,
                            Target::Lines {
                                path: target,
                                side,
                                end,
                                ..
                            } => {
                                let line_side = if line.line_type == DiffLineType::Delete {
                                    Side::Old
                                } else {
                                    Side::New
                                };
                                target == &path
                                    && *side == line_side
                                    && (if *side == Side::Old {
                                        line.position.old_lineno
                                    } else {
                                        line.position.new_lineno
                                    }) == Some(*end)
                            }
                            Target::Source { .. } => false,
                        };
                        if matches {
                            return Some((index, note.id));
                        }
                        index += 1;
                    }
                }
                match &note.target {
                    Target::File { path: target }
                    | Target::Hunk { path: target, .. }
                    | Target::Lines { path: target, .. }
                        if target == &path =>
                    {
                        Some((0, note.id))
                    }
                    _ => None,
                }
            })
            .collect()
    }

    fn navigate_note(&mut self, direction: HunkDirection) -> bool {
        let mut positions = self.note_positions();
        positions.sort_unstable();
        let selected = if self.view == View::Files {
            self.files.selected
        } else {
            self.diff_selected
        };
        let target = if let Some(active) = self
            .active_note
            .and_then(|id| positions.iter().position(|(_, note)| *note == id))
        {
            match direction {
                HunkDirection::Next => positions.get(active + 1),
                HunkDirection::Previous => {
                    active.checked_sub(1).and_then(|index| positions.get(index))
                }
            }
        } else {
            match direction {
                HunkDirection::Next => positions.iter().find(|(index, _)| *index >= selected),
                HunkDirection::Previous => {
                    positions.iter().rev().find(|(index, _)| *index <= selected)
                }
            }
        };
        let Some(&(index, id)) = target else {
            self.message = Some("No more comments in this file".into());
            return true;
        };
        if self.view == View::Files {
            self.files.selected = index;
        } else {
            self.diff_selected = index;
        }
        self.active_note = Some(id);
        self.message = Some("Comment selected · e edit · E editor · dd delete".into());
        true
    }

    fn navigate_note_hunk(&mut self, direction: HunkDirection) -> bool {
        if self.view != View::Files {
            return self.move_to_hunk(direction);
        }
        if self.files.request.mode != Mode::History {
            return false;
        }
        let Some(diff) = &self.files.history_diff else {
            return false;
        };
        let mut offset = 0;
        let starts = diff
            .hunks
            .iter()
            .map(|hunk| {
                let start = offset;
                offset += hunk.lines.len();
                start
            })
            .collect::<Vec<_>>();
        let next = match direction {
            HunkDirection::Next => starts
                .into_iter()
                .find(|index| *index > self.files.selected),
            HunkDirection::Previous => starts
                .into_iter()
                .rev()
                .find(|index| *index < self.files.selected),
        };
        if let Some(index) = next {
            self.files.selected = index;
            return true;
        }
        false
    }
}

/// Keep only viewport rows around the selected code row or the text cursor.
/// Callers project at most two screens of code before adding local annotations.
pub(super) fn projected_rows(
    mut rows: Vec<Line<'_>>,
    focus: usize,
    height: usize,
) -> Vec<Line<'_>> {
    if height == 0 {
        return Vec::new();
    }
    let start = focus
        .saturating_sub(height / 2)
        .min(rows.len().saturating_sub(height));
    rows.drain(..start);
    rows.truncate(height);
    rows
}

pub(super) struct RowProjection<'a> {
    rows: Vec<Line<'a>>,
    focus: Option<usize>,
    height: usize,
}

impl<'a> RowProjection<'a> {
    pub(super) fn new(height: usize) -> Self {
        Self {
            rows: Vec::new(),
            focus: None,
            height,
        }
    }
    pub(super) fn focus_here(&mut self, offset: usize) {
        self.focus = Some(self.rows.len() + offset);
    }
    pub(super) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    pub(super) fn push(&mut self, line: Line<'a>) {
        self.extend([line]);
    }
    pub(super) fn extend(&mut self, lines: impl IntoIterator<Item = Line<'a>>) {
        for line in lines {
            self.rows.push(line);
            let start = self.focus.map_or_else(
                || self.rows.len().saturating_sub(self.height),
                |focus| {
                    focus
                        .saturating_sub(self.height / 2)
                        .min(self.rows.len().saturating_sub(self.height))
                },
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
    pub(super) fn finish(self) -> Vec<Line<'a>> {
        projected_rows(self.rows, self.focus.unwrap_or(0), self.height)
    }
}

#[derive(Clone, Copy)]
pub(super) struct DiffProjection<'a, 'p> {
    pub diff: &'a FileDiff,
    pub path: &'p str,
    pub syntax: &'a [Vec<StyledSpan>],
    pub emphasis: &'a [Vec<(usize, usize)>],
    pub selected: usize,
    pub horizontal: usize,
    pub visual: Option<usize>,
    pub focused: bool,
    pub width: usize,
    pub height: usize,
}

impl App {
    pub(super) fn annotated_diff_rows<'a>(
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
        let editing = self.note_editor.is_some();
        let mut editor_projected = false;
        for note in &self.review.draft.notes {
            if matches!(&note.target, Target::File { path: target } if target == path) {
                if self.active_note == Some(note.id) && !editing {
                    rows.focus_here(0);
                }
                if self
                    .note_editor
                    .as_ref()
                    .is_none_or(|editor| editor.id != Some(note.id))
                {
                    rows.extend(note_lines(note, width, height));
                }
            }
        }
        if let Some(editor) = &self.note_editor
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
                    if index == selected && !editing && self.active_note.is_none() {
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
                        self.note_editor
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
                        syntax.get(index).map(Vec::as_slice).unwrap_or_default(),
                        emphasis.get(index).map(Vec::as_slice).unwrap_or_default(),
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
                            || self.active_note == Some(note.id)
                                && index == selected
                                && matches!(&note.target, Target::Hunk { path: target, .. } | Target::Lines { path: target, .. } if target == path)
                        {
                            if self.active_note == Some(note.id) && !editing {
                                rows.focus_here(0);
                            }
                            if self
                                .note_editor
                                .as_ref()
                                .is_none_or(|editor| editor.id != Some(note.id))
                            {
                                rows.extend(note_lines(note, width, height));
                            }
                        }
                    }
                    if let Some(editor) = &self.note_editor {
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
            && let Some(editor) = &self.note_editor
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

#[cfg(test)]
mod tests {
    use super::super::{DiffKey, DiffLinePosition, Event, note_editor_projection};
    use super::*;

    fn editor(text: &str) -> NoteEditor {
        NoteEditor::new(None, Target::File { path: "a".into() }, None, text.into())
    }

    fn app() -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        git2::Repository::init(dir.path()).unwrap();
        let mut app = App::new(dir.path().to_owned(), View::Status, 30, None, None);
        app.focus = Focus::Diff;
        app.diff_key = Some(DiffKey {
            path: "a".into(),
            staged: false,
        });
        app.diff = Some(FileDiff {
            hunks: vec![asyncgit::sync::diff::Hunk {
                header_hash: 42,
                lines: vec![
                    asyncgit::DiffLine {
                        line_type: DiffLineType::Header,
                        content: "@@ -1 +1 @@".into(),
                        ..Default::default()
                    },
                    asyncgit::DiffLine {
                        line_type: DiffLineType::Delete,
                        content: "old".into(),
                        position: DiffLinePosition {
                            old_lineno: Some(1),
                            new_lineno: None,
                        },
                    },
                    asyncgit::DiffLine {
                        line_type: DiffLineType::Add,
                        content: "new".into(),
                        position: DiffLinePosition {
                            old_lineno: None,
                            new_lineno: Some(1),
                        },
                    },
                ],
            }],
            lines: 3,
            ..Default::default()
        });
        app.diff_selected = 2;
        (dir, app)
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn note_cursor_edits_unicode_and_moves_across_lines() {
        let mut editor = editor("a界b\néx");
        editor.input(key(KeyCode::Home));
        editor.input(key(KeyCode::Right));
        editor.input(key(KeyCode::Char('!')));
        assert_eq!(editor.text, "a界b\né!x");
        editor.input(key(KeyCode::Backspace));
        editor.input(key(KeyCode::Delete));
        assert_eq!(editor.text, "a界b\né");
        editor.input(key(KeyCode::Up));
        assert_eq!(editor.cursor, 1);
        editor.input(key(KeyCode::Delete));
        assert_eq!(editor.text, "ab\né");
        editor.input(key(KeyCode::End));
        editor.input(key(KeyCode::Down));
        assert_eq!(editor.cursor, editor.text.len());
    }

    #[test]
    fn note_paste_and_shift_enter_do_not_save_and_invalid_save_keeps_editor() {
        let (_dir, mut app) = app();
        app.open_note(false);
        app.handle_note_editor_key(key(KeyCode::Enter));
        assert!(app.note_editor.as_ref().unwrap().error.is_some());
        assert_eq!(app.review.draft.notes.len(), 0);
        assert!(app.handle(Event::Paste("first\r\nsecond\u{1b}".into())));
        app.handle_note_editor_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        app.handle_note_editor_key(key(KeyCode::Char('x')));
        assert_eq!(app.note_editor.as_ref().unwrap().text, "first\nsecond\nx");
        assert_eq!(app.review.draft.notes.len(), 0);
        app.handle_note_editor_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        assert!(app.note_editor.is_none());
        assert_eq!(app.review.draft.notes[0].text, "first\nsecond\nx");
    }

    #[test]
    fn cancelling_changed_comment_requires_confirmation() {
        let (_dir, mut app) = app();
        app.open_note(false);
        app.paste_note("keep me");
        app.handle_note_editor_key(key(KeyCode::Esc));
        assert!(app.note_editor.as_ref().unwrap().discard_confirmation);
        app.handle_note_editor_key(key(KeyCode::Char('n')));
        assert_eq!(app.note_editor.as_ref().unwrap().text, "keep me");
        app.handle_note_editor_key(key(KeyCode::Esc));
        app.handle_note_editor_key(key(KeyCode::Char('y')));
        assert!(app.note_editor.is_none());
    }

    #[test]
    fn overlapping_comments_use_a_chooser_and_respect_diff_side() {
        let (_dir, mut app) = app();
        app.review
            .add(
                "old note".into(),
                Target::Lines {
                    path: "a".into(),
                    side: Side::Old,
                    start: 1,
                    end: 1,
                },
                None,
            )
            .unwrap();
        app.review
            .add(
                "new note".into(),
                Target::Lines {
                    path: "a".into(),
                    side: Side::New,
                    start: 1,
                    end: 1,
                },
                None,
            )
            .unwrap();
        app.review
            .add("file note".into(), Target::File { path: "a".into() }, None)
            .unwrap();
        assert_eq!(app.matching_note_ids(), vec![1, 2]);
        app.edit_selected_note();
        assert_eq!(app.note_chooser.as_ref().unwrap().ids, vec![1, 2]);
        app.handle_note_chooser_key(key(KeyCode::Enter));
        assert_eq!(app.note_editor.as_ref().unwrap().text, "new note");
    }

    #[test]
    fn note_navigation_visits_overlapping_comments_and_dd_is_consistent() {
        let (_dir, mut app) = app();
        app.review
            .add("one".into(), Target::File { path: "a".into() }, None)
            .unwrap();
        app.review
            .add(
                "two".into(),
                Target::Hunk {
                    path: "a".into(),
                    header: 42,
                },
                None,
            )
            .unwrap();
        app.diff_selected = 0;
        for id in [0, 1] {
            app.handle_key(key(KeyCode::Char(']')));
            app.handle_key(key(KeyCode::Char('n')));
            assert_eq!(app.active_note, Some(id));
        }
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.review.draft.notes.len(), 2);
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.review.draft.notes.len(), 1);
        app.view = View::History;
        app.history_detail = true;
        app.history_focus = HistoryFocus::Diff;
        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.review.draft.notes.len(), 0);
        app.view = View::Files;
        app.files.path = Some("a".into());
        app.files.source_focus = true;
        app.review
            .add(
                "source".into(),
                Target::Source {
                    path: "a".into(),
                    range: None,
                },
                None,
            )
            .unwrap();
        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.review.draft.notes.len(), 0);
        app.files.request.mode = Mode::History;
        app.files.history_diff = app.diff.clone();
        app.files.content = Content::History(vec![crate::files::FileCommit {
            id: "a".repeat(40),
            author: "A".into(),
            subject: "s".into(),
        }]);
        assert!(app.open_note(true));
        let target = app.note_editor.take().unwrap().target;
        app.review.add("history".into(), target, None).unwrap();
        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.review.draft.notes.len(), 0);
    }

    #[test]
    fn note_rendering_stays_bounded_and_keeps_long_editor_cursor_visible() {
        let (_dir, mut app) = app();
        app.open_note(false);
        app.paste_note(&"long line words\n".repeat(20_000));
        for (width, height) in [(32, 8), (100, 20), (12, 4)] {
            let editor = app.note_editor.as_ref().unwrap();
            let (rows, cursor) = note_editor_projection(editor, width, height);
            assert!(rows.len() <= height.max(4));
            assert!(cursor < rows.len());
            assert!(
                rows[cursor]
                    .spans
                    .iter()
                    .any(|span| span.content.contains('▏'))
            );
            let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(
                u16::try_from(width).unwrap(),
                u16::try_from(height).unwrap(),
            ))
            .unwrap();
            terminal
                .draw(|frame| app.draw_diff(frame, frame.area()))
                .unwrap();
            assert!(
                terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .any(|cell| cell.symbol() == "▏")
            );
        }
        let mut projection = RowProjection::new(5);
        for _ in 0..10_000 {
            projection.push(Line::raw("before"));
            assert!(projection.rows.len() <= 5);
        }
        projection.focus_here(0);
        projection.push(Line::raw("selected"));
        for _ in 0..10_000 {
            projection.push(Line::raw("after"));
            assert!(projection.rows.len() <= 5);
        }
        assert!(
            projection
                .finish()
                .iter()
                .any(|line| line.spans[0].content == "selected")
        );
    }

    #[test]
    fn reverse_range_editor_and_unavailable_file_editor_stay_visible() {
        let (_dir, mut app) = app();
        app.diff = Some(FileDiff {
            hunks: vec![asyncgit::sync::diff::Hunk {
                header_hash: 42,
                lines: (1..=100)
                    .map(|number| asyncgit::DiffLine {
                        line_type: DiffLineType::Add,
                        content: format!("row {number}").into(),
                        position: DiffLinePosition {
                            old_lineno: None,
                            new_lineno: Some(number),
                        },
                    })
                    .collect(),
            }],
            lines: 100,
            ..Default::default()
        });
        app.diff_selected = 2;
        app.visual_anchor = Some(80);
        assert!(app.open_note(false));
        app.paste_note("range comment");
        let render = |app: &App| {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(64, 10)).unwrap();
            terminal
                .draw(|frame| app.draw_diff(frame, frame.area()))
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
        };
        let text = render(&app);
        assert!(text.contains("range comment▏"));
        assert!(text.contains("Comment on lines 3–81"));
        app.note_editor = None;
        app.diff = None;
        app.open_file_note();
        app.paste_note("file comment");
        assert!(render(&app).contains("file comment▏"));
    }

    #[test]
    fn stale_source_navigation_clamps_the_line_and_keeps_comment_editable() {
        let (_dir, mut app) = app();
        app.view = View::Files;
        app.files.path = Some("a".into());
        app.files.source_focus = true;
        app.files.content = Content::Source(crate::files::Source {
            lines: vec!["remaining".into()],
            text: "remaining".into(),
            snapshot: 1,
        });
        app.review
            .add(
                "stale comment".into(),
                Target::Source {
                    path: "a".into(),
                    range: Some((90, 100)),
                },
                None,
            )
            .unwrap();
        app.review.draft.notes[0].stale = true;
        app.handle_key(key(KeyCode::Char(']')));
        app.handle_key(key(KeyCode::Char('n')));
        assert_eq!(app.files.selected, 0);
        assert_eq!(app.active_note, Some(0));
        app.handle_key(key(KeyCode::Char('e')));
        assert_eq!(app.note_editor.as_ref().unwrap().text, "stale comment");
    }
}
