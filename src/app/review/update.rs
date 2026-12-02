use crate::app::{
    App, View,
    diff::HunkDirection,
    history::HistoryFocus,
    review::{Anchor, Side, Target, source_line},
    status::Focus,
};
use crate::repository::tracked_file::{Content, Mode};
use crate::repository::{DiffLine, DiffLineType, FileDiff};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Clone, Copy)]
pub(in crate::app) enum Prefix {
    Match,
    Around,
    Inside,
    Goto,
}

/// A line in the displayed source or diff. Diff runs stop at headers, gaps,
/// old/new side changes and hunk boundaries, so every selected range is commentable.
pub(super) struct PreviewLine<'a> {
    text: &'a str,
    location: Option<(usize, Side, u32)>,
}

impl PreviewLine<'_> {
    fn blank(&self) -> bool {
        self.text.trim_end_matches(['\r', '\n']).is_empty()
    }
}

fn contiguous(left: &PreviewLine<'_>, right: &PreviewLine<'_>) -> bool {
    match (left.location, right.location) {
        (Some((hunk, side, number)), Some((next_hunk, next_side, next_number))) => {
            hunk == next_hunk && side == next_side && number.checked_add(1) == Some(next_number)
        }
        _ => false,
    }
}

pub(super) fn paragraph(
    lines: &[PreviewLine<'_>],
    selected: usize,
    around: bool,
) -> Option<(usize, usize)> {
    let current = lines.get(selected)?;
    current.location?;
    let mut selected = selected;
    if current.blank() {
        let mut next = selected;
        while next + 1 < lines.len()
            && lines[next].blank()
            && contiguous(&lines[next], &lines[next + 1])
        {
            next += 1;
        }
        if lines[next].blank() {
            while selected > 0
                && lines[selected].blank()
                && contiguous(&lines[selected - 1], &lines[selected])
            {
                selected -= 1;
            }
        } else {
            selected = next;
        }
    }
    let current = &lines[selected];
    let blank = current.blank();
    let mut start = selected;
    let mut end = selected;
    while start > 0
        && contiguous(&lines[start - 1], &lines[start])
        && lines[start - 1].blank() == blank
    {
        start -= 1;
    }
    while end + 1 < lines.len()
        && contiguous(&lines[end], &lines[end + 1])
        && lines[end + 1].blank() == blank
    {
        end += 1;
    }
    if around {
        // Around includes the following empty separator lines.
        while end + 1 < lines.len()
            && contiguous(&lines[end], &lines[end + 1])
            && lines[end + 1].blank() != blank
        {
            end += 1;
        }
    }
    Some((start, end))
}

pub(super) fn diff_preview_lines(diff: &FileDiff) -> Vec<PreviewLine<'_>> {
    diff.hunks
        .iter()
        .enumerate()
        .flat_map(|(hunk, entry)| {
            entry.lines.iter().map(move |line| {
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
                PreviewLine {
                    text: &line.content,
                    location: number
                        .filter(|_| line.line_type != DiffLineType::Header)
                        .map(|number| (hunk, side, number)),
                }
            })
        })
        .collect()
}

pub(in crate::app) fn diff_note(
    diff: &FileDiff,
    path: String,
    selected: usize,
    visual: Option<usize>,
    snapshot: u64,
    whole_hunk: bool,
) -> Result<(Target, Option<Anchor>), String> {
    let lines = diff
        .hunks
        .iter()
        .enumerate()
        .flat_map(|(index, hunk)| hunk.lines.iter().map(move |line| (line, index)))
        .collect::<Vec<_>>();
    let (line, hunk) = *lines.get(selected).ok_or("Select a code line to comment")?;
    if whole_hunk {
        return Ok((
            Target::Hunk {
                path,
                header: diff.hunks[hunk].header_hash,
            },
            None,
        ));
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
    }
    .ok_or("Select a code line, or use N to comment on the whole hunk")?;
    let first = visual.unwrap_or(selected).min(selected);
    let last = visual.unwrap_or(selected).max(selected);
    let mut expected = None;
    let mut start = number;
    let mut end = number;
    for index in first..=last {
        let (candidate, candidate_hunk) = *lines
            .get(index)
            .ok_or("Selection is no longer available; select it again")?;
        let candidate_side = if candidate.line_type == DiffLineType::Delete {
            Side::Old
        } else {
            Side::New
        };
        let candidate_number = if candidate_side == Side::Old {
            candidate.position.old_lineno
        } else {
            candidate.position.new_lineno
        }
        .ok_or("Range must contain numbered lines")?;
        if candidate_hunk != hunk
            || candidate_side != side
            || expected.is_some_and(|wanted| wanted != candidate_number)
        {
            return Err("Range must be contiguous lines on one side in one hunk".into());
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
            .hunks
            .iter()
            .enumerate()
            .flat_map(|(index, hunk)| hunk.lines.iter().map(move |line| (line, index)))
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

    fn preview_lines(&self) -> Vec<PreviewLine<'_>> {
        if self.view == View::Files {
            if self.files.request.mode == Mode::Source {
                return match &self.files.content {
                    Content::Source(source) => source
                        .lines
                        .iter()
                        .enumerate()
                        .map(|(index, text)| PreviewLine {
                            text,
                            location: Some((0, Side::New, source_line(index))),
                        })
                        .collect(),
                    _ => Vec::new(),
                };
            }
            return self
                .files
                .history_diff
                .as_ref()
                .map_or_default(diff_preview_lines);
        }
        self.diff.file.as_ref().map_or_default(diff_preview_lines)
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
        if !self.preview_focused() {
            // A focus/content update must never reinterpret a pending suffix
            // as a normal command (notably p = push).
            if self.notes.preview_prefix.take().is_some() {
                return Some(true);
            }
            return None;
        }
        if let Some(prefix) = self.notes.preview_prefix.take() {
            self.chrome.pending_g = false;
            self.files.pending_g = false;
            self.notes.pending_delete = false;
            self.notes.pending_navigation = None;
            if key.code == KeyCode::Esc {
                return Some(true);
            }
            match (prefix, key.code) {
                (Prefix::Match, KeyCode::Char('a')) if key.modifiers.is_empty() => {
                    self.notes.preview_prefix = Some(Prefix::Around);
                }
                (Prefix::Match, KeyCode::Char('i')) if key.modifiers.is_empty() => {
                    self.notes.preview_prefix = Some(Prefix::Inside);
                }
                (Prefix::Around | Prefix::Inside, KeyCode::Char('p'))
                    if key.modifiers.is_empty() =>
                {
                    let range = paragraph(
                        &self.preview_lines(),
                        self.preview_cursor(),
                        matches!(prefix, Prefix::Around),
                    );
                    if let Some((start, end)) = range {
                        self.set_preview_selection(end, Some(start));
                    } else {
                        self.chrome.message =
                            Some("Select a code line to choose a paragraph".into());
                    }
                }
                (Prefix::Goto, KeyCode::Char('g')) if key.modifiers.is_empty() => {
                    self.move_preview(0);
                }
                (Prefix::Goto, KeyCode::Char('e')) if key.modifiers.is_empty() => {
                    self.move_preview(self.preview_lines().len().saturating_sub(1));
                }
                _ => {
                    self.chrome.message = Some(
                        "Unknown selection key · map around paragraph · mip inside paragraph"
                            .into(),
                    );
                }
            }
            return Some(true);
        }
        // Let an existing bracket sequence consume its next key before starting
        // a different prefix (and never let an incomplete sequence stage/push).
        if self.notes.pending_navigation.is_some() {
            return None;
        }
        if key.modifiers.is_empty() {
            match key.code {
                KeyCode::Char('m') => self.notes.preview_prefix = Some(Prefix::Match),
                KeyCode::Char('g') => self.notes.preview_prefix = Some(Prefix::Goto),
                KeyCode::Char(';') => self.set_preview_selection(self.preview_cursor(), None),
                KeyCode::Esc if self.preview_selection().is_some() => {
                    self.set_preview_selection(self.preview_cursor(), None);
                }
                KeyCode::Char('x') => {
                    let cursor = self.preview_cursor();
                    let lines = self.preview_lines();
                    if lines.get(cursor).is_none_or(|line| line.location.is_none()) {
                        return Some(false);
                    }
                    let (start, end) = self.preview_selection().unwrap_or((cursor, cursor));
                    let end = if self.preview_selection().is_some()
                        && end + 1 < lines.len()
                        && contiguous(&lines[end], &lines[end + 1])
                    {
                        end + 1
                    } else {
                        end
                    };
                    self.set_preview_selection(end, Some(start));
                }
                _ => return None,
            }
            self.notes.pending_delete = false;
            return Some(true);
        }
        if key.modifiers == KeyModifiers::CONTROL {
            let amount = match key.code {
                KeyCode::Char('d') => 10,
                KeyCode::Char('u') => -10,
                KeyCode::Char('f') => 20,
                KeyCode::Char('b') => -20,
                _ => return None,
            };
            let cursor = self
                .preview_cursor()
                .saturating_add_signed(amount)
                .min(self.preview_lines().len().saturating_sub(1));
            self.notes.pending_delete = false;
            return Some(self.move_preview(cursor));
        }
        None
    }

    pub(in crate::app) fn navigate_paragraph(&mut self, direction: HunkDirection) -> bool {
        if !self.preview_focused() {
            return false;
        }
        let lines = self.preview_lines();
        let cursor = self.preview_cursor();
        let starts = (0..lines.len()).filter(|&index| {
            lines[index].location.is_some()
                && !lines[index].blank()
                && (index == 0
                    || lines[index - 1].blank()
                    || !contiguous(&lines[index - 1], &lines[index]))
        });
        let target = match direction {
            HunkDirection::Next => starts.into_iter().find(|index| *index > cursor),
            HunkDirection::Previous => starts.into_iter().rev().find(|index| *index < cursor),
        };
        if let Some(target) = target {
            self.move_preview(target)
        } else {
            false
        }
    }
}
