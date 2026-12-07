use super::{SourceContent, SourcePane};
use crate::app::{
    Effect, SyntaxJob, SyntaxTarget, View,
    keymap::{self, HistorySourceKey, Nav},
    review::{Side, line_anchor},
    update::Reducer,
};
use crate::highlight::StyledSpan;
use crate::repository::{
    Command, RepositoryResult,
    files::CommitSource,
    path::{storage_bytes, worktree_abs},
};
use crossterm::event::KeyEvent;
use std::path::Path;

impl Reducer<'_> {
    pub(super) fn open_commit_source(&mut self) -> bool {
        let history = &self.app.history;
        let Some((id, path)) = self.app.diff.loaded().and_then(|d| d.commit()) else {
            return false;
        };
        let Some(entry) = history.selected_entry().filter(|e| e.id == id) else {
            return false;
        };
        let Some((_, status)) = history
            .detail
            .tree
            .selected_file()
            .filter(|(p, _)| *p == storage_bytes(path).as_ref())
        else {
            return false;
        };
        let anchor = self.app.selected_review_line().map(line_anchor);
        let parent = matches!(anchor, Some((Side::Old, _))) || *status == 'D';
        let row = anchor
            .and_then(|(_, line)| line)
            .and_then(|line| usize::try_from(line.saturating_sub(1)).ok())
            .unwrap_or(0);
        let revision = history.detail.source_revision.wrapping_add(1);
        let source_id = if parent {
            entry.parents.first().map_or("(missing)", String::as_str)
        } else {
            id
        };
        let pane = SourcePane {
            revision,
            id: source_id.into(),
            parent,
            path: path.into(),
            row,
            column: 0,
            content: SourceContent::Loading,
        };
        if self
            .queue_repository(Command::CommitSource {
                revision,
                id: id.into(),
                path: path.into(),
                parent,
            })
            .is_ok()
        {
            self.app.history.detail.source_revision = revision;
            self.app.history.detail.source = Some(pane);
            self.app.chrome.pending_g = false;
        }
        true
    }

    pub(super) fn handle_history_source_key(&mut self, key: KeyEvent) -> bool {
        let action = keymap::history_source(key);
        let pending_g = std::mem::take(&mut self.app.chrome.pending_g);
        let detail = &mut self.app.history.detail;
        let Some(pane) = &mut detail.source else {
            return false;
        };
        match action {
            Some(HistorySourceKey::Back) => detail.source = None,
            Some(HistorySourceKey::Move(nav)) => {
                let Some(lines) = pane.lines() else {
                    return false;
                };
                let end = lines.len().saturating_sub(1);
                match nav {
                    Nav::Down => pane.row = pane.row.saturating_add(1).min(end),
                    Nav::Up => pane.row = pane.row.saturating_sub(1),
                    Nav::PageDown => pane.row = pane.row.saturating_add(10).min(end),
                    Nav::PageUp => pane.row = pane.row.saturating_sub(10),
                    Nav::Left => pane.column = pane.column.saturating_sub(4),
                    Nav::Right => pane.column = pane.column.saturating_add(4),
                    Nav::Bottom => pane.row = end,
                    Nav::Top => pane.row = 0,
                    Nav::GPrefix if pending_g => pane.row = 0,
                    Nav::GPrefix => self.app.chrome.pending_g = true,
                }
            }
            None => return false,
        }
        true
    }

    fn current_source(&mut self, revision: u64) -> Option<&mut SourcePane> {
        let history = &mut self.app.history;
        if self.app.view != View::History || !history.detail.open || history.branches.open {
            return None;
        }
        history
            .detail
            .source
            .as_mut()
            .filter(|p| p.revision == revision)
    }

    pub(in crate::app) fn complete_commit_source(
        &mut self,
        revision: u64,
        result: RepositoryResult<CommitSource>,
    ) -> bool {
        let Some(pane) = self.current_source(revision) else {
            return false;
        };
        if !matches!(pane.content, SourceContent::Loading) {
            return false;
        }
        match result {
            Err(e) => pane.content = SourceContent::Error(crate::report::error_summary(&e)),
            Ok(blob) => {
                pane.id = blob.id;
                pane.row = pane.row.min(blob.source.lines.len().saturating_sub(1));
                pane.content = SourceContent::Loaded {
                    lines: blob.source.lines,
                    syntax: Vec::new(),
                };
                let job = SyntaxJob {
                    target: SyntaxTarget::CommitSource { revision },
                    path: worktree_abs(Path::new(""), &pane.path),
                    text: blob.source.text,
                };
                self.effects.push(Effect::Highlight(job));
            }
        }
        true
    }
    pub(in crate::app) fn apply_commit_source_syntax(
        &mut self,
        revision: u64,
        syntax: Vec<Vec<StyledSpan>>,
    ) -> bool {
        let Some(pane) = self.current_source(revision) else {
            return false;
        };
        let SourceContent::Loaded { syntax: styles, .. } = &mut pane.content else {
            return false;
        };
        *styles = syntax;
        true
    }
}
