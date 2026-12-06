use crate::app::{App, Effect, SyntaxJob, SyntaxTarget, View, status::Focus};
use crate::repository::FileDiff;
use crate::repository::path::worktree_abs;
use std::path::Path;
use unicode_width::UnicodeWidthStr;

impl App {
    /// Opens the shown diff's worktree file in the editor, at the selected line in a diff.
    pub(in crate::app) fn open_selected_file(&mut self) -> bool {
        let path = if self.view == View::History {
            let Some((_, path)) = self.diff.loaded().and_then(super::LoadedDiff::commit) else {
                return false;
            };
            path.to_owned()
        } else {
            let Some(key) = self.selected_key() else {
                return false;
            };
            key.path
        };
        let (path, relative) = crate::paths::worktree_file(&self.settings.root, &path);
        let line = if self.view == View::History || self.status.focus == Focus::Diff {
            self.selected_review_line()
                .and_then(|line| line.position.new_lineno)
        } else {
            None
        };
        let Some(command) = self.editor_command() else {
            return true;
        };
        self.context.effects.push(Effect::EditWorktree {
            command,
            path,
            relative,
            line,
        });
        true
    }

    pub(in crate::app) fn move_diff_selection(&mut self, amount: isize) -> bool {
        let old = self.diff.selected;
        self.diff.selected = self
            .diff
            .selected
            .saturating_add_signed(amount)
            .min(self.diff_len().saturating_sub(1));
        old != self.diff.selected
    }

    pub(in crate::app) fn diff_len(&self) -> usize {
        self.diff.file().map_or(0, |diff| diff.lines)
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
