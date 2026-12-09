use crate::app::update::Reducer;
use crate::app::{App, Effect, SyntaxJob, SyntaxTarget, View, keymap::Nav, status::Focus};
use crate::paths::MoveSelection;
use crate::repository::FileDiff;
use crate::repository::path::worktree_abs;
use std::path::Path;
use unicode_width::UnicodeWidthStr;

/// Rows `PageUp`/`PageDown` move where no pane height is measured.
pub(in crate::app) const PAGE_ROWS: usize = 10;
/// Columns per `h`/`l` sideways scroll.
pub(in crate::app) const SCROLL_COLUMNS: usize = 4;

impl Reducer<'_> {
    /// Opens the shown diff's worktree file in the editor, at the selected line in a diff.
    pub(in crate::app) fn open_selected_file(&mut self) -> bool {
        let path = if self.app.view == View::History {
            let Some((_, path)) = self.app.diff.loaded().and_then(super::LoadedDiff::commit) else {
                return false;
            };
            path.to_owned()
        } else {
            let Some(key) = self.selected_key() else {
                return false;
            };
            key.path
        };
        let (path, relative) = crate::paths::worktree_file(&self.app.settings.root, &path);
        let line = if self.app.view == View::History || self.app.status.focus == Focus::Diff {
            self.app
                .selected_review_line()
                .and_then(|line| line.position.new_lineno)
        } else {
            None
        };
        let Some(command) = self.editor_command() else {
            return true;
        };
        self.effects.push(Effect::EditWorktree {
            command,
            path,
            relative,
            line,
        });
        true
    }
}

impl App {
    pub(in crate::app) fn diff_len(&self) -> usize {
        self.diff.file().map_or(0, |diff| diff.lines)
    }
}

/// Moves cursor `row` up to `last` or scrolls `column` up to `max_column`; reports change.
/// Caller arms lone `g`, so `GPrefix` here is `gg`.
pub(in crate::app) fn move_viewport(
    nav: Nav,
    row: &mut usize,
    column: &mut usize,
    last: usize,
    max_column: usize,
) -> bool {
    let old = (*row, *column);
    match nav {
        Nav::Up => *row = row.saturating_sub(1),
        Nav::Down => *row = row.saturating_add(1).min(last),
        Nav::PageUp => *row = row.saturating_sub(PAGE_ROWS),
        Nav::PageDown => *row = row.saturating_add(PAGE_ROWS).min(last),
        Nav::Top | Nav::GPrefix => *row = 0,
        Nav::Bottom => *row = last,
        Nav::Left => *column = column.saturating_sub(SCROLL_COLUMNS),
        Nav::Right => *column = column.saturating_add(SCROLL_COLUMNS).min(max_column),
    }
    (*row, *column) != old
}

/// Tree movement for `nav`; pages are `height` rows. Caller arms lone `g`.
pub(in crate::app) const fn tree_move(nav: Nav, height: usize) -> MoveSelection {
    match nav {
        Nav::Up => MoveSelection::Up,
        Nav::Down => MoveSelection::Down,
        Nav::PageUp => MoveSelection::PageUp(height),
        Nav::PageDown => MoveSelection::PageDown(height),
        Nav::Top | Nav::GPrefix => MoveSelection::Top,
        Nav::Bottom => MoveSelection::End,
        Nav::Left => MoveSelection::Left,
        Nav::Right => MoveSelection::Right,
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
