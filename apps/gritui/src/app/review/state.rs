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
pub enum Side {
    Old,
    New,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub path: String,
    pub side: Side,
    pub start: u32,
    pub end: u32,
    pub excerpt: String,
    pub excerpt_offset: u32,
    pub context_before: Option<String>,
    pub context_after: Option<String>,
    pub snapshot: u64,
    pub stale: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub id: u64,
    pub text: String,
    pub target: Target,
    pub anchor: Option<Anchor>,
    pub stale: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub notes: Vec<Note>,
}

#[derive(Default)]
pub struct Review {
    pub draft: Draft,
    exported: Draft,
    undo: Vec<Draft>,
    redo: Vec<Draft>,
    next_id: u64,
}

impl Review {
    pub fn dirty(&self) -> bool {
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

    pub fn add(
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

    pub fn edit(&mut self, id: u64, text: String) -> ReviewResult<()> {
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

    pub fn delete(&mut self, id: u64) {
        self.mutate(|draft| draft.notes.retain(|note| note.id != id));
    }
    pub fn undo(&mut self) {
        if let Some(draft) = self.undo.pop() {
            self.redo.push(self.draft.clone());
            self.draft = draft;
        }
    }
    pub fn redo(&mut self) {
        if let Some(draft) = self.redo.pop() {
            self.undo.push(self.draft.clone());
            self.draft = draft;
        }
    }
    pub fn mark_exported(&mut self, draft: Draft) {
        self.exported = draft;
    }

    pub fn mark_commit_stale(&mut self, commit: &str) {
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

    pub fn reconcile_renames(&mut self, renames: &[(String, String)]) {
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

    pub fn mark_content_unavailable(&mut self, path: &str) {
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

    pub fn reconcile_source(&mut self, path: &str, source: Option<(&[String], u64)>) {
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

    pub fn reconcile(&mut self, path: &str, snapshot: u64, lines: &[(Side, u32, String)]) {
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
    use crate::repository::status_path_label;
    if let Some((commit, file)) = path.split_once(':')
        && commit.len() == 40
        && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
        && let Some(prefix) = commit.get(..8)
    {
        format!("{prefix}:{}", status_path_label(file))
    } else {
        status_path_label(path).into_owned()
    }
}

pub fn markdown(draft: &Draft) -> ReviewResult<String> {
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn undo_retains_the_latest_hundred_changes() {
        let mut review = Review::default();
        review
            .add("0".into(), Target::File { path: "a".into() }, None)
            .unwrap();
        for value in 1..=110 {
            review.edit(0, value.to_string()).unwrap();
        }
        review.undo();
        assert_eq!(review.draft.notes[0].text, "109");
        for _ in 0..99 {
            review.undo();
        }
        assert_eq!(review.draft.notes[0].text, "10");
        review.undo();
        assert_eq!(review.draft.notes[0].text, "10");
        review.redo();
        assert_eq!(review.draft.notes[0].text, "11");
    }

    #[test]
    fn source_ranges_require_the_entire_excerpt_and_ignore_diff_refresh() {
        let mut review = Review::default();
        review
            .add(
                "note".into(),
                Target::Source {
                    path: "a".into(),
                    range: Some((1, 2)),
                },
                Some(Anchor {
                    path: "a".into(),
                    side: Side::New,
                    start: 1,
                    end: 2,
                    excerpt: "one\ntwo".into(),
                    excerpt_offset: 0,
                    context_before: None,
                    context_after: None,
                    snapshot: 1,
                    stale: false,
                }),
            )
            .unwrap();
        review.reconcile("a", 2, &[]);
        assert!(!review.draft.notes[0].anchor.as_ref().unwrap().stale);
        review.reconcile_source(
            "a",
            Some((&["prefix".into(), "one".into(), "two".into()], 3)),
        );
        assert!(matches!(
            review.draft.notes[0].target,
            Target::Source {
                range: Some((2, 3)),
                ..
            }
        ));
        review.reconcile_source("a", Some((&["one".into(), "edited".into()], 4)));
        assert!(review.draft.notes[0].stale);
        assert_eq!(
            review.draft.notes[0].anchor.as_ref().unwrap().excerpt,
            "one\ntwo"
        );
        assert!(
            markdown(&review.draft)
                .unwrap()
                .contains("(source) (stale)")
        );
    }

    #[test]
    fn history_paths_keep_full_identity_but_render_short_hashes() {
        let path = "bb9346cb9f52e8ff950c630745cb9e69394fc8c2:apps/gritui/Cargo.toml";
        assert_eq!(display_path(path), "bb9346cb:apps/gritui/Cargo.toml");
        assert_eq!(
            display_path("apps/gritui/Cargo.toml"),
            "apps/gritui/Cargo.toml"
        );
    }

    #[test]
    fn reconciliation_preserves_only_unique_excerpt() {
        let mut review = Review::default();
        review
            .add(
                "note".into(),
                Target::Lines {
                    path: "a".into(),
                    side: Side::New,
                    start: 2,
                    end: 2,
                },
                Some(Anchor {
                    path: "a".into(),
                    side: Side::New,
                    start: 2,
                    end: 2,
                    excerpt: "x".into(),
                    excerpt_offset: 0,
                    context_before: None,
                    context_after: None,
                    snapshot: 1,
                    stale: false,
                }),
            )
            .unwrap();
        review.reconcile("a", 2, &[(Side::New, 4, "x".into())]);
        assert!(matches!(
            review.draft.notes[0].target,
            Target::Lines {
                start: 4,
                end: 4,
                ..
            }
        ));
        review.reconcile(
            "a",
            3,
            &[(Side::New, 4, "x".into()), (Side::New, 5, "x".into())],
        );
        assert!(review.draft.notes[0].anchor.as_ref().unwrap().stale);
    }

    #[test]
    fn unique_rename_retargets_note_and_anchor() {
        let mut review = Review::default();
        review
            .add(
                "note".into(),
                Target::Lines {
                    path: "old".into(),
                    side: Side::New,
                    start: 1,
                    end: 1,
                },
                Some(Anchor {
                    path: "old".into(),
                    side: Side::New,
                    start: 1,
                    end: 1,
                    excerpt: "x".into(),
                    excerpt_offset: 0,
                    context_before: None,
                    context_after: None,
                    snapshot: 1,
                    stale: false,
                }),
            )
            .unwrap();
        review.reconcile_renames(&[("old".into(), "new".into())]);
        assert!(
            matches!(&review.draft.notes[0].target, Target::Lines { path, .. } if path == "new")
        );
        assert_eq!(review.draft.notes[0].anchor.as_ref().unwrap().path, "new");
    }

    #[test]
    fn unavailable_content_stales_non_file_notes_only() {
        let mut review = Review::default();
        review
            .add("file".into(), Target::File { path: "a".into() }, None)
            .unwrap();
        review
            .add(
                "hunk".into(),
                Target::Hunk {
                    path: "a".into(),
                    header: 1,
                },
                None,
            )
            .unwrap();
        review.mark_content_unavailable("a");
        assert!(!review.draft.notes[0].stale);
        assert!(review.draft.notes[1].stale);
    }
}
