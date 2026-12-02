use crate::app::{App, SyntaxJob, SyntaxTarget};
use crate::repository::{DiffLine, DiffLineType, FileDiff};
use grit_lib::repo_relpath::worktree_abs;
use std::path::Path;
use unicode_width::UnicodeWidthStr;

impl App {
    pub(in crate::app) fn move_diff_selection(&mut self, amount: isize) -> bool {
        let old = self.diff.selected;
        self.diff.selected = self
            .diff
            .selected
            .saturating_add_signed(amount)
            .min(self.diff_len().saturating_sub(1));
        old != self.diff.selected
    }

    pub(in crate::app) fn move_to_hunk(&mut self, direction: HunkDirection) -> bool {
        let Some(diff) = &self.diff.file else {
            return false;
        };
        let mut headers = diff
            .diff_lines()
            .enumerate()
            .filter_map(|(index, line)| (line.line_type == DiffLineType::Header).then_some(index));
        let target = match direction {
            HunkDirection::Previous => headers.filter(|&index| index < self.diff.selected).last(),
            HunkDirection::Next => headers.find(|&index| index > self.diff.selected),
        };
        let Some(target) = target else {
            return false;
        };
        self.diff.selected = target;
        true
    }

    pub(in crate::app) fn selected_line_with_hunk(&self) -> Option<(&DiffLine, usize)> {
        self.line_at(self.diff.selected)
    }

    pub(in crate::app) fn line_at(&self, index: usize) -> Option<(&DiffLine, usize)> {
        let mut current = 0;
        for (hunk, h) in self.diff.file.as_ref()?.hunks.iter().enumerate() {
            for line in &h.lines {
                if current == index {
                    return Some((line, hunk));
                }
                current += 1;
            }
        }
        None
    }

    pub(in crate::app) fn diff_len(&self) -> usize {
        self.diff.file.as_ref().map_or(0, |diff| diff.lines)
    }
}

/// The widest line in terminal columns, the limit for scrolling the diff sideways.
pub(in crate::app) fn max_line_width(diff: &FileDiff) -> usize {
    diff.diff_lines()
        .map(|line| UnicodeWidthStr::width(line.content.as_ref()))
        .max()
        .unwrap_or(0)
}

/// Highlights the diff's lines as one text, in display order.
pub(in crate::app) fn syntax_job(target: SyntaxTarget, path: &str, diff: &FileDiff) -> SyntaxJob {
    let lines: Vec<&str> = diff
        .diff_lines()
        .map(|line| line.content.as_ref())
        .collect();
    SyntaxJob {
        target,
        path: worktree_abs(Path::new(""), path),
        text: lines.join("\n"),
    }
}

#[derive(Clone, Copy)]
pub(in crate::app) enum HunkDirection {
    Previous,
    Next,
}
