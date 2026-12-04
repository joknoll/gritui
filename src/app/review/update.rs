use crate::app::keymap;
use crate::app::keymap::PreviewKey;
use crate::app::{
    App, View,
    history::HistoryFocus,
    review::{Anchor, Target, line_anchor},
    status::Focus,
};
use crate::repository::files::{Content, Mode};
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
    pub(in crate::app) fn message(self) -> &'static str {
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
    path: String,
    selected: usize,
    visual: Option<usize>,
    snapshot: u64,
) -> Result<(Target, Option<Anchor>), NoteRejection> {
    let lines = diff.lines_with_hunk().collect::<Vec<_>>();
    let (line, hunk) = *lines.get(selected).ok_or(NoteRejection::NoLine)?;
    let (side, number) = line_anchor(line);
    let number = number.ok_or(NoteRejection::NoLine)?;
    let first = visual.unwrap_or(selected).min(selected);
    let last = visual.unwrap_or(selected).max(selected);
    let mut expected = None;
    let mut start = number;
    let mut end = number;
    for index in first..=last {
        let (candidate, candidate_hunk) = *lines.get(index).ok_or(NoteRejection::SelectionGone)?;
        let (candidate_side, candidate_number) = line_anchor(candidate);
        let candidate_number = candidate_number.ok_or(NoteRejection::Unnumbered)?;
        if candidate_hunk != hunk
            || candidate_side != side
            || expected.is_some_and(|wanted| wanted != candidate_number)
        {
            return Err(NoteRejection::NotContiguous);
        }
        if index == first {
            start = candidate_number;
        }
        end = candidate_number;
        expected = candidate_number.checked_add(1);
    }
    let anchor = Anchor {
        path: path.clone(),
        side,
        start,
        end,
        excerpt: line.content.to_string(),
        excerpt_offset: number.saturating_sub(start),
        context_before: selected
            .checked_sub(1)
            .and_then(|index| lines.get(index))
            .filter(|(line, _)| line.line_type != DiffLineType::Header)
            .map(|(line, _)| line.content.to_string()),
        context_after: lines
            .get(selected + 1)
            .filter(|(line, _)| line.line_type != DiffLineType::Header)
            .map(|(line, _)| line.content.to_string()),
        snapshot,
        stale: false,
    };
    Ok((
        Target::Lines {
            path,
            side,
            start,
            end,
        },
        Some(anchor),
    ))
}

impl App {
    pub(in crate::app) fn review_diff_path(&self) -> Option<String> {
        if self.view != View::Files {
            return self.diff.key.as_ref().map(|key| key.path.clone());
        }
        if self.files.request.mode != Mode::History {
            return None;
        }
        let Content::History(entries) = &self.files.content else {
            return None;
        };
        Some(format!(
            "{}:{}",
            entries.get(self.files.history_selected)?.id,
            self.files.path.as_ref()?
        ))
    }

    pub(in crate::app) fn review_diff(&self) -> Option<&FileDiff> {
        if self.view == View::Files {
            self.files.history_diff.as_ref()
        } else {
            self.diff.file.as_ref()
        }
    }

    pub(in crate::app) fn selected_review_line(&self) -> Option<(&DiffLine, usize)> {
        self.review_diff()?
            .lines_with_hunk()
            .nth(self.preview_cursor())
    }

    pub(in crate::app) fn preview_focused(&self) -> bool {
        match self.view {
            View::Status => self.status.focus == Focus::Diff,
            View::History => {
                self.history.detail
                    && !self.history.branches_open
                    && self.history.focus == HistoryFocus::Diff
            }
            View::Files => {
                self.files.source_focus
                    && matches!(self.files.request.mode, Mode::Source | Mode::History)
            }
        }
    }

    /// The number of rows in the focused diff or source.
    fn preview_len(&self) -> usize {
        if self.view == View::Files {
            if self.files.request.mode == Mode::Source {
                return match &self.files.content {
                    Content::Source(source) => source.lines.len(),
                    _ => 0,
                };
            }
            return self
                .files
                .history_diff
                .as_ref()
                .map_or(0, |diff| diff.lines_with_hunk().count());
        }
        self.diff
            .file
            .as_ref()
            .map_or(0, |diff| diff.lines_with_hunk().count())
    }

    fn preview_cursor(&self) -> usize {
        if self.view == View::Files {
            self.files.selected
        } else {
            self.diff.selected
        }
    }

    pub(in crate::app) fn preview_selection(&self) -> Option<(usize, usize)> {
        if !self.preview_focused() {
            return None;
        }
        let anchor = if self.view == View::Files {
            self.files.visual
        } else {
            self.diff.visual_anchor
        }?;
        Some((
            anchor.min(self.preview_cursor()),
            anchor.max(self.preview_cursor()),
        ))
    }

    fn set_preview_selection(&mut self, cursor: usize, anchor: Option<usize>) {
        if self.view == View::Files {
            self.files.selected = cursor;
            self.files.visual = anchor;
        } else {
            self.diff.selected = cursor;
            self.diff.visual_anchor = anchor;
        }
        self.notes.active = None;
    }

    fn move_preview(&mut self, cursor: usize) -> bool {
        let anchor = if self.view == View::Files {
            self.files.visual
        } else {
            self.diff.visual_anchor
        };
        self.set_preview_selection(cursor, anchor);
        true
    }

    pub(in crate::app) fn handle_preview_shortcut(&mut self, key: KeyEvent) -> Option<bool> {
        // Let a bracket sequence consume its next key (and never let an incomplete sequence
        // stage or push).
        if !self.preview_focused() || self.notes.pending_navigation.is_some() {
            return None;
        }
        match keymap::preview(key)? {
            PreviewKey::Collapse => self.set_preview_selection(self.preview_cursor(), None),
            PreviewKey::ClearSelection => {
                self.preview_selection()?;
                self.set_preview_selection(self.preview_cursor(), None);
            }
            PreviewKey::Scroll(amount) => {
                let cursor = self
                    .preview_cursor()
                    .saturating_add_signed(amount)
                    .min(self.preview_len().saturating_sub(1));
                self.notes.pending_delete = false;
                return Some(self.move_preview(cursor));
            }
        }
        self.notes.pending_delete = false;
        Some(true)
    }
}
