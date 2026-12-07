use crate::app::keymap;
use crate::app::keymap::PreviewKey;
use crate::app::update::Reducer;
use crate::app::{
    App, View,
    history::HistoryFocus,
    review::{ReviewPath, Target, line_anchor},
    status::Focus,
};
use crate::repository::{DiffLine, DiffLineType, FileDiff};
use crossterm::event::KeyEvent;

/// Why the selected diff rows cannot carry a note; each variant is shown to the user.
pub(in crate::app) enum NoteRejection {
    NoLine,
    SelectionGone,
    Unnumbered,
    NotContiguous,
}

impl NoteRejection {
    pub(in crate::app) const fn message(self) -> &'static str {
        match self {
            Self::NoLine => "Select a code line to comment",
            Self::SelectionGone => "Selection is no longer available; select it again",
            Self::Unnumbered => "Range must contain numbered lines",
            Self::NotContiguous => "Range must be contiguous lines on one side in one hunk",
        }
    }
}

/// The note target for the selected diff rows.
pub(in crate::app) fn diff_note(
    diff: &FileDiff,
    path: ReviewPath,
    selected: usize,
    visual: Option<usize>,
) -> Result<Target, NoteRejection> {
    let lines = diff.lines_with_hunk().collect::<Vec<_>>();
    let (line, hunk) = *lines.get(selected).ok_or(NoteRejection::NoLine)?;
    let (side, number) = line_anchor(line);
    let number = number
        .filter(|&number| number != 0)
        .ok_or(NoteRejection::NoLine)?;
    let first = visual.unwrap_or(selected).min(selected);
    let last = visual.unwrap_or(selected).max(selected);
    let mut start = number;
    let mut previous: Option<u32> = None;
    for index in first..=last {
        let (candidate, candidate_hunk) = *lines.get(index).ok_or(NoteRejection::SelectionGone)?;
        let (candidate_side, candidate_number) = line_anchor(candidate);
        let candidate_number = candidate_number
            .filter(|&number| number != 0)
            .ok_or(NoteRejection::Unnumbered)?;
        if candidate_hunk != hunk
            || candidate_side != side
            || previous.is_some_and(|number| number.checked_add(1) != Some(candidate_number))
        {
            return Err(NoteRejection::NotContiguous);
        }
        if previous.is_none() {
            start = candidate_number;
        }
        previous = Some(candidate_number);
    }
    let context = |index: usize| {
        lines
            .get(index)
            .filter(|(line, _)| line.line_type != DiffLineType::Header)
            .map(|(line, _)| line.content.to_string())
    };
    Target::diff_lines(
        path,
        side,
        (start, previous.unwrap_or(number)),
        number,
        line.content.to_string(),
        selected.checked_sub(1).and_then(context),
        selected.checked_add(1).and_then(context),
    )
    .ok_or(NoteRejection::NotContiguous)
}

impl App {
    pub(in crate::app) fn review_diff_path(&self) -> Option<ReviewPath> {
        if self.view != View::Files {
            return self.diff.review_path();
        }
        let (id, path) = self.files.selected_history_commit()?;
        Some(ReviewPath::Commit {
            id: id.into(),
            path: path.into(),
        })
    }

    pub(in crate::app) fn review_diff(&self) -> Option<&FileDiff> {
        if self.view == View::Files {
            self.files.history_diff().map(|loaded| &loaded.file)
        } else {
            self.diff.file()
        }
    }

    pub(in crate::app) fn selected_review_line(&self) -> Option<&DiffLine> {
        self.review_diff()?.diff_lines().nth(self.preview_cursor())
    }

    pub(in crate::app) fn preview_focused(&self) -> bool {
        match self.view {
            View::Status => self.status.focus == Focus::Diff,
            View::History => {
                self.history.detail.open
                    && !self.history.branches.open
                    && !self.history.branch_review.open
                    && !self.history.detail.source_open()
                    && self.history.detail.focus == HistoryFocus::Diff
            }
            View::Files => self.files.source_focus,
            View::Tickets => false,
        }
    }

    /// The number of rows in the focused diff or source.
    fn preview_len(&self) -> usize {
        if self.view == View::Files {
            return self.files.preview_len();
        }
        self.diff_len()
    }

    /// The cursor row and range anchor of the source or diff that takes review keys: Files
    /// keeps its own, Status and History share the diff's.
    pub(in crate::app) fn preview_rows(&self) -> (usize, Option<usize>) {
        if self.view == View::Files {
            (self.files.selected(), self.files.visual)
        } else {
            (self.diff.selected, self.diff.visual_anchor)
        }
    }

    pub(in crate::app) fn set_preview_cursor(&mut self, row: usize) {
        if self.view == View::Files {
            self.files.set_selected(row);
        } else {
            self.diff.selected = row;
        }
    }

    /// Ends a line-range selection in both the diff and the Files source.
    pub(in crate::app) const fn clear_visual_selection(&mut self) {
        self.diff.visual_anchor = None;
        self.files.visual = None;
    }

    fn preview_visual_mut(&mut self) -> &mut Option<usize> {
        if self.view == View::Files {
            &mut self.files.visual
        } else {
            &mut self.diff.visual_anchor
        }
    }

    pub(in crate::app) fn preview_cursor(&self) -> usize {
        self.preview_rows().0
    }

    pub(in crate::app) fn preview_selection(&self) -> Option<(usize, usize)> {
        if !self.preview_focused() {
            return None;
        }
        let (cursor, anchor) = self.preview_rows();
        let anchor = anchor?;
        Some((anchor.min(cursor), anchor.max(cursor)))
    }

    fn set_preview_selection(&mut self, cursor: usize, anchor: Option<usize>) {
        self.set_preview_cursor(cursor);
        *self.preview_visual_mut() = anchor;
        self.notes.active = None;
    }

    /// Toggles the line range of the focused source or diff.
    pub(in crate::app) fn toggle_preview_range(&mut self) -> bool {
        if !self.preview_focused() {
            return false;
        }
        let selected = self.preview_cursor();
        let visual = self.preview_visual_mut();
        *visual = visual.xor(Some(selected));
        true
    }
}

impl Reducer<'_> {
    pub(in crate::app) fn handle_preview_shortcut(&mut self, key: KeyEvent) -> Option<bool> {
        // Let a bracket sequence consume its next key (and never let an incomplete sequence
        // stage or push).
        if !self.app.preview_focused() || self.app.notes.pending_navigation.is_some() {
            return None;
        }
        match keymap::preview(key)? {
            PreviewKey::Collapse => self
                .app
                .set_preview_selection(self.app.preview_cursor(), None),
            PreviewKey::ClearSelection => {
                self.app.preview_selection()?;
                self.app
                    .set_preview_selection(self.app.preview_cursor(), None);
            }
            PreviewKey::Scroll(amount) => {
                let cursor = self
                    .app
                    .preview_cursor()
                    .saturating_add_signed(amount)
                    .min(self.app.preview_len().saturating_sub(1));
                self.app.set_preview_cursor(cursor);
                self.app.notes.deselect();
                return Some(true);
            }
        }
        self.app.notes.pending_delete = false;
        Some(true)
    }
}
