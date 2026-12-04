use crate::repository::DiffLine;
use crate::repository::DiffLineType;
use std::fmt::Write as _;

use rootcause::Report;
use thiserror::Error;

const UNDO_LIMIT: usize = 100;

#[derive(Debug, Error)]
pub(crate) enum ReviewError {
    #[error("note cannot be blank")]
    BlankNote,
    #[error("review is empty")]
    EmptyReview,
}

type ReviewResult<T> = Result<T, Report<ReviewError>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Side {
    Old,
    New,
}

/// The side a diff line is noted on and its number there; deletions sit on the old side.
pub(in crate::app) fn line_anchor(line: &DiffLine) -> (Side, Option<u32>) {
    if line.line_type == DiffLineType::Delete {
        (Side::Old, line.position.old_lineno)
    } else {
        (Side::New, line.position.new_lineno)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) enum Target {
    File {
        path: String,
    },
    /// Worktree source, distinct from a staged/unstaged diff target.
    Source {
        path: String,
        range: Option<(u32, u32)>,
    },
    Hunk {
        path: String,
        header: u64,
    },
    Lines {
        path: String,
        side: Side,
        start: u32,
        end: u32,
    },
}

impl Target {
    /// The path of the diff the target is in; worktree source targets are in none.
    pub(in crate::app) fn diff_path(&self) -> Option<&str> {
        match self {
            Self::File { path } | Self::Hunk { path, .. } | Self::Lines { path, .. } => Some(path),
            Self::Source { .. } => None,
        }
    }

    /// Whether the target spans a diff line: a line range holding it, or its hunk.
    pub(in crate::app) fn covers(&self, side: Side, number: Option<u32>, hunk: u64) -> bool {
        match self {
            Self::Lines {
                side: target_side,
                start,
                end,
                ..
            } => {
                *target_side == side
                    && number.is_some_and(|number| (*start..=*end).contains(&number))
            }
            Self::Hunk { header, .. } => *header == hunk,
            Self::File { .. } | Self::Source { .. } => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Anchor {
    pub(in crate::app) path: String,
    pub(in crate::app) side: Side,
    pub(in crate::app) start: u32,
    pub(in crate::app) end: u32,
    pub(in crate::app) excerpt: String,
    pub(in crate::app) excerpt_offset: u32,
    pub(in crate::app) context_before: Option<String>,
    pub(in crate::app) context_after: Option<String>,
    pub(in crate::app) snapshot: u64,
    pub(in crate::app) stale: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Note {
    pub(in crate::app) id: u64,
    pub(in crate::app) text: String,
    pub(in crate::app) target: Target,
    pub(in crate::app) anchor: Option<Anchor>,
    pub(in crate::app) stale: bool,
}

#[derive(Clone, Default, PartialEq)]
pub(crate) struct Draft {
    pub(in crate::app) notes: Vec<Note>,
}

#[derive(Default)]
pub(in crate::app) struct Review {
    draft: Draft,
    exported: Draft,
    undo: Vec<Draft>,
    redo: Vec<Draft>,
    next_id: u64,
}

impl Review {
    pub(in crate::app) fn draft(&self) -> &Draft {
        &self.draft
    }

    pub(in crate::app) fn notes(&self) -> &[Note] {
        &self.draft.notes
    }

    pub(in crate::app) fn dirty(&self) -> bool {
        self.draft != self.exported
    }

    fn mutate(&mut self, change: impl FnOnce(&mut Draft)) {
        let before = self.draft.clone();
        change(&mut self.draft);
        if self.draft != before {
            self.undo.push(before);
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }

    pub(in crate::app) fn add(
        &mut self,
        text: String,
        target: Target,
        anchor: Option<Anchor>,
    ) -> ReviewResult<()> {
        if text.trim().is_empty() {
            return Err(Report::new(ReviewError::BlankNote));
        }
        let id = self.next_id;
        self.next_id += 1;
        self.mutate(|draft| {
            draft.notes.push(Note {
                id,
                text,
                target,
                anchor,
                stale: false,
            });
        });
        Ok(())
    }

    pub(in crate::app) fn edit(&mut self, id: u64, text: String) -> ReviewResult<()> {
        if text.trim().is_empty() {
            return Err(Report::new(ReviewError::BlankNote));
        }
        self.mutate(|draft| {
            if let Some(note) = draft.notes.iter_mut().find(|note| note.id == id) {
                note.text = text;
            }
        });
        Ok(())
    }

    pub(in crate::app) fn delete(&mut self, id: u64) {
        self.mutate(|draft| draft.notes.retain(|note| note.id != id));
    }
    pub(in crate::app) fn undo(&mut self) {
        if let Some(draft) = self.undo.pop() {
            self.redo.push(self.draft.clone());
            self.draft = draft;
        }
    }
    pub(in crate::app) fn redo(&mut self) {
        if let Some(draft) = self.redo.pop() {
            self.undo.push(self.draft.clone());
            self.draft = draft;
        }
    }
    pub(in crate::app) fn mark_exported(&mut self, draft: Draft) {
        self.exported = draft;
    }

    pub(in crate::app) fn mark_commit_stale(&mut self, commit: &str) {
        let prefix = format!("{commit}:");
        self.mutate(|draft| {
            for note in &mut draft.notes {
                let path = match &note.target {
                    Target::Source { path, .. }
                    | Target::File { path }
                    | Target::Hunk { path, .. }
                    | Target::Lines { path, .. } => path,
                };
                if path.starts_with(&prefix) {
                    note.stale = true;
                    if let Some(anchor) = &mut note.anchor {
                        anchor.stale = true;
                    }
                }
            }
        });
    }

    pub(in crate::app) fn reconcile_renames(&mut self, renames: &[(String, String)]) {
        for note in &mut self.draft.notes {
            let path = match &mut note.target {
                Target::Source { path, .. }
                | Target::File { path }
                | Target::Hunk { path, .. }
                | Target::Lines { path, .. } => path,
            };
            let matches = renames
                .iter()
                .filter(|(old, _)| old == path)
                .collect::<Vec<_>>();
            if matches.len() == 1 {
                let new_path = &matches[0].1;
                *path = new_path.clone();
                if let Some(anchor) = &mut note.anchor {
                    anchor.path.clone_from(new_path);
                }
            } else if matches.len() > 1 {
                note.stale = true;
                if let Some(anchor) = &mut note.anchor {
                    anchor.stale = true;
                }
            }
        }
    }

    pub(in crate::app) fn mark_content_unavailable(&mut self, path: &str) {
        for note in &mut self.draft.notes {
            let note_path = match &note.target {
                Target::Source { .. } | Target::File { .. } => continue,
                Target::Hunk { path, .. } | Target::Lines { path, .. } => path,
            };
            if note_path == path {
                note.stale = true;
                if let Some(anchor) = &mut note.anchor {
                    anchor.stale = true;
                }
            }
        }
    }

    /// Marks source notes stale when their path left the tracked file set.
    pub(in crate::app) fn mark_untracked_sources(&mut self, tracked: impl Fn(&str) -> bool) {
        for note in &mut self.draft.notes {
            if let Target::Source { path, .. } = &note.target
                && !tracked(path)
            {
                note.stale = true;
                if let Some(anchor) = &mut note.anchor {
                    anchor.stale = true;
                }
            }
        }
    }

    pub(in crate::app) fn reconcile_source(
        &mut self,
        path: &str,
        source: Option<(&[String], u64)>,
    ) {
        for note in &mut self.draft.notes {
            let Target::Source {
                path: target_path,
                range,
            } = &mut note.target
            else {
                continue;
            };
            if target_path != path || range.is_none() {
                continue;
            }
            let Some(anchor) = &mut note.anchor else {
                continue;
            };
            let mut matched = None;
            if let Some((lines, snapshot)) = source {
                let excerpt = anchor.excerpt.split('\n').collect::<Vec<_>>();
                for (start, window) in lines.windows(excerpt.len()).enumerate() {
                    if window
                        .iter()
                        .map(String::as_str)
                        .eq(excerpt.iter().copied())
                        && anchor.context_before.as_ref().is_none_or(|text| {
                            start.checked_sub(1).and_then(|i| lines.get(i)) == Some(text)
                        })
                        && anchor
                            .context_after
                            .as_ref()
                            .is_none_or(|text| lines.get(start + excerpt.len()) == Some(text))
                    {
                        if matched.is_some() {
                            matched = None;
                            break;
                        }
                        matched = Some((start, snapshot));
                    }
                }
            }
            if let Some((start, snapshot)) = matched {
                let width = anchor.end - anchor.start;
                anchor.start = u32::try_from(start.saturating_add(1)).unwrap_or(u32::MAX);
                anchor.end = anchor.start.saturating_add(width);
                anchor.snapshot = snapshot;
                *range = Some((anchor.start, anchor.end));
            }
            anchor.stale = matched.is_none();
            note.stale = anchor.stale;
        }
    }

    pub(in crate::app) fn reconcile(
        &mut self,
        path: &str,
        snapshot: u64,
        lines: &[(Side, u32, String)],
    ) {
        for note in &mut self.draft.notes {
            if matches!(note.target, Target::Source { .. }) {
                continue;
            }
            let Some(anchor) = &mut note.anchor else {
                continue;
            };
            if anchor.path != path {
                continue;
            }
            let matches = lines
                .iter()
                .enumerate()
                .filter(|(index, (side, _, text))| {
                    *side == anchor.side
                        && text == &anchor.excerpt
                        && anchor.context_before.as_ref().is_none_or(|expected| {
                            index
                                .checked_sub(1)
                                .and_then(|previous| lines.get(previous))
                                .is_some_and(|(_, _, text)| text == expected)
                        })
                        && anchor.context_after.as_ref().is_none_or(|expected| {
                            lines
                                .get(index + 1)
                                .is_some_and(|(_, _, text)| text == expected)
                        })
                })
                .map(|(_, line)| line)
                .collect::<Vec<_>>();
            if matches.len() == 1 {
                let (_, number, _) = matches[0];
                let width = anchor.end - anchor.start;
                anchor.start = number.saturating_sub(anchor.excerpt_offset);
                anchor.end = anchor.start.saturating_add(width);
                anchor.snapshot = snapshot;
                anchor.stale = false;
                note.stale = false;
                if let Target::Lines { start, end, .. } = &mut note.target {
                    *start = anchor.start;
                    *end = anchor.end;
                }
            } else {
                anchor.stale = true;
            }
        }
    }
}

pub(crate) fn display_path(path: &str) -> String {
    use crate::paths::stored_path_label;
    if let Some((commit, file)) = path.split_once(':')
        && commit.len() == 40
        && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
        && let Some(prefix) = commit.get(..8)
    {
        format!("{prefix}:{}", stored_path_label(file))
    } else {
        stored_path_label(path).into_owned()
    }
}

pub(in crate::app) fn markdown(draft: &Draft) -> ReviewResult<String> {
    if draft.notes.is_empty() {
        return Err(Report::new(ReviewError::EmptyReview));
    }
    let mut output = String::from("## Review notes\n\n");
    for (index, note) in draft.notes.iter().enumerate() {
        let target = match &note.target {
            Target::Source { path, range } => match range {
                Some((start, end)) if start != end => format!("`{path}:{start}-{end}` (source)"),
                Some((start, _)) => format!("`{path}:{start}` (source)"),
                None => format!("`{path}` (source)"),
            },
            Target::File { path } => format!("`{}`", display_path(path)),
            Target::Hunk { path, .. } => format!("`{}: hunk`", display_path(path)),
            Target::Lines {
                path,
                side,
                start,
                end,
            } => format!(
                "`{}:{start}{}{}`",
                display_path(path),
                if start == end {
                    String::new()
                } else {
                    format!("-{end}")
                },
                if *side == Side::Old { " (old)" } else { "" }
            ),
        };
        let mut stale = "";
        if note.stale || note.anchor.as_ref().is_some_and(|anchor| anchor.stale) {
            stale = " (stale)";
        }
        let _ = writeln!(
            output,
            "{}. **{target}{stale}** {}",
            index + 1,
            note.text.trim().replace('\n', "\n   ")
        );
    }
    Ok(output)
}

/// One-based line number for a zero-based row index.
pub(crate) fn source_line(index: usize) -> u32 {
    u32::try_from(index.saturating_add(1)).unwrap_or(u32::MAX)
}
