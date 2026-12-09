use crate::repository::DiffLine;
use crate::repository::DiffLineType;

use rootcause::Report;
use thiserror::Error;

#[derive(Debug, Error)]
pub(crate) enum ReviewError {
    #[error("there are no comments to copy")]
    EmptyReview,
    #[error("no more comment IDs are available")]
    NoteIdsExhausted,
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
pub(in crate::app) enum ReviewPath {
    Status(String),
    Commit { id: String, path: String },
}

impl ReviewPath {
    /// The Grit storage string preserves the exact repository path bytes.
    pub(in crate::app) fn path(&self) -> &str {
        match self {
            Self::Status(path) | Self::Commit { path, .. } => path,
        }
    }

    fn label(&self) -> String {
        let label = crate::paths::stored_path_label(self.path());
        match self {
            Self::Status(_) => label.into_owned(),
            Self::Commit { id, .. } => {
                format!("{}:{label}", id.chars().take(8).collect::<String>())
            }
        }
    }
}

/// Ordered one-based display coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct LineRange {
    start: u32,
    end: u32,
}

impl LineRange {
    const fn new(start: u32, end: u32) -> Option<Self> {
        if start == 0 || start > end {
            return None;
        }
        Some(Self { start, end })
    }

    pub(in crate::app) const fn bounds(self) -> (u32, u32) {
        (self.start, self.end)
    }

    pub(in crate::app) fn contains(self, number: u32) -> bool {
        (self.start..=self.end).contains(&number)
    }

    fn moved_to(self, start: u32) -> Option<Self> {
        let width = self.end.checked_sub(self.start)?;
        Some(Self {
            start,
            end: start.saturating_add(width),
        })
    }

    fn label(self) -> String {
        let (start, end) = self.bounds();
        if start == end {
            return start.to_string();
        }
        format!("{start}-{end}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LineContext {
    before: Option<String>,
    after: Option<String>,
}

impl LineContext {
    fn matches(&self, before: Option<&String>, after: Option<&String>) -> bool {
        self.before.as_ref().is_none_or(|text| before == Some(text))
            && self.after.as_ref().is_none_or(|text| after == Some(text))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct DiffLines {
    side: Side,
    range: LineRange,
    excerpt: String,
    excerpt_offset: u32,
    context: LineContext,
}

impl DiffLines {
    pub(in crate::app) const fn location(&self) -> (Side, LineRange) {
        (self.side, self.range)
    }

    fn relocate(&self, lines: &[(Side, u32, String)]) -> Option<LineRange> {
        let text_at = |index: usize| lines.get(index).map(|(_, _, text)| text);
        let matches = lines.iter().enumerate().filter(|(index, (side, _, text))| {
            *side == self.side
                && text == &self.excerpt
                && self.context.matches(
                    index.checked_sub(1).and_then(text_at),
                    index.checked_add(1).and_then(text_at),
                )
        });
        let (_, (_, number, _)) = only_match(matches)?;
        // When lines above the excerpt are gone, the range shrinks to start at line 1.
        let below = self
            .range
            .end
            .checked_sub(self.range.start)?
            .checked_sub(self.excerpt_offset)?;
        LineRange::new(
            number.saturating_sub(self.excerpt_offset).max(1),
            number.saturating_add(below),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct SourceLines {
    range: LineRange,
    excerpt: Vec<String>,
    context: LineContext,
}

impl SourceLines {
    fn relocate(&self, lines: &[String]) -> Option<LineRange> {
        let matches = lines
            .windows(self.excerpt.len())
            .enumerate()
            .filter(|(start, window)| {
                *window == self.excerpt
                    && self.context.matches(
                        start.checked_sub(1).and_then(|index| lines.get(index)),
                        start
                            .checked_add(window.len())
                            .and_then(|index| lines.get(index)),
                    )
            });
        let (start, _) = only_match(matches)?;
        self.range.moved_to(source_line(start)?)
    }
}

fn only_match<T>(mut matches: impl Iterator<Item = T>) -> Option<T> {
    let found = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(found)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) enum Target {
    File {
        path: ReviewPath,
    },
    Lines {
        path: ReviewPath,
        lines: DiffLines,
    },
    /// Worktree source, distinct from a staged/unstaged diff target.
    SourceFile {
        path: String,
    },
    SourceLines {
        path: String,
        lines: SourceLines,
    },
}

impl Target {
    pub(super) fn diff_lines(
        path: ReviewPath,
        side: Side,
        range: (u32, u32),
        excerpt_line: u32,
        excerpt: String,
        before: Option<String>,
        after: Option<String>,
    ) -> Option<Self> {
        let range = LineRange::new(range.0, range.1)?;
        if !range.contains(excerpt_line) {
            return None;
        }
        Some(Self::Lines {
            path,
            lines: DiffLines {
                side,
                range,
                excerpt,
                excerpt_offset: excerpt_line.checked_sub(range.start)?,
                context: LineContext { before, after },
            },
        })
    }

    /// Captures a range and the full excerpt from the same source snapshot.
    pub(in crate::app) fn source_lines(
        path: String,
        source: &[String],
        first_row: usize,
        last_row: usize,
    ) -> Option<Self> {
        let range = LineRange::new(source_line(first_row)?, source_line(last_row)?)?;
        let excerpt = source.get(first_row..=last_row)?.to_vec();
        let before = first_row
            .checked_sub(1)
            .and_then(|index| source.get(index))
            .cloned();
        let after = last_row
            .checked_add(1)
            .and_then(|index| source.get(index))
            .cloned();
        Some(Self::SourceLines {
            path,
            lines: SourceLines {
                range,
                excerpt,
                context: LineContext { before, after },
            },
        })
    }

    /// The path of the diff the target is in; worktree source targets are in none.
    pub(in crate::app) const fn diff_path(&self) -> Option<&ReviewPath> {
        match self {
            Self::File { path } | Self::Lines { path, .. } => Some(path),
            Self::SourceFile { .. } | Self::SourceLines { .. } => None,
        }
    }

    pub(in crate::app) fn source_location(&self) -> Option<(&str, Option<LineRange>)> {
        match self {
            Self::SourceFile { path } => Some((path, None)),
            Self::SourceLines { path, lines } => Some((path, Some(lines.range))),
            Self::File { .. } | Self::Lines { .. } => None,
        }
    }

    /// Whether the target is a line range holding the diff line.
    pub(in crate::app) fn covers(&self, side: Side, number: Option<u32>) -> bool {
        match self {
            Self::Lines { lines, .. } => {
                lines.side == side && number.is_some_and(|number| lines.range.contains(number))
            }
            Self::File { .. } | Self::SourceFile { .. } | Self::SourceLines { .. } => false,
        }
    }

    fn markdown_label(&self) -> String {
        match self {
            Self::File { path } => format!("`{}`", path.label()),
            Self::Lines { path, lines } => {
                let side = if lines.side == Side::Old {
                    " (old)"
                } else {
                    ""
                };
                format!("`{}:{}{side}`", path.label(), lines.range.label())
            }
            Self::SourceFile { path } => format!("`{path}` (source)"),
            Self::SourceLines { path, lines } => {
                format!("`{path}:{}` (source)", lines.range.label())
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Freshness {
    Current,
    /// Relocation through the diff could not be verified; the last known range stays marked.
    Uncertain,
    /// The old range no longer marks live lines.
    Stale,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Note {
    pub(in crate::app) id: u64,
    pub(in crate::app) text: String,
    pub(in crate::app) target: Target,
    freshness: Freshness,
}

impl Note {
    pub(in crate::app) const fn is_stale(&self) -> bool {
        !matches!(self.freshness, Freshness::Current)
    }

    pub(in crate::app) const fn marks_lines(&self) -> bool {
        !matches!(self.freshness, Freshness::Stale)
    }
}

#[derive(Clone, Default, PartialEq)]
pub(crate) struct Draft {
    notes: Vec<Note>,
}

#[derive(Default)]
pub(in crate::app) struct Review {
    draft: Draft,
    exported: Draft,
    next_id: u64,
}

impl Review {
    pub(in crate::app) const fn draft(&self) -> &Draft {
        &self.draft
    }

    pub(in crate::app) fn notes(&self) -> &[Note] {
        &self.draft.notes
    }

    pub(in crate::app) fn dirty(&self) -> bool {
        self.draft != self.exported
    }

    pub(in crate::app) fn add(&mut self, text: String, target: Target) -> ReviewResult<()> {
        let id = self.next_id;
        self.next_id = id
            .checked_add(1)
            .ok_or_else(|| Report::new(ReviewError::NoteIdsExhausted))?;
        self.draft.notes.push(Note {
            id,
            text,
            target,
            freshness: Freshness::Current,
        });
        Ok(())
    }

    pub(in crate::app) fn edit(&mut self, id: u64, text: String) {
        if let Some(note) = self.draft.notes.iter_mut().find(|note| note.id == id) {
            note.text = text;
        }
    }

    pub(in crate::app) fn delete(&mut self, id: u64) {
        self.draft.notes.retain(|note| note.id != id);
    }

    pub(in crate::app) fn mark_exported(&mut self, draft: Draft) {
        self.exported = draft;
    }

    pub(in crate::app) fn mark_commit_stale(&mut self, commit: &str) {
        for note in &mut self.draft.notes {
            if matches!(note.target.diff_path(), Some(ReviewPath::Commit { id, .. }) if id == commit)
            {
                note.freshness = Freshness::Stale;
            }
        }
    }

    pub(in crate::app) fn mark_content_unavailable(&mut self, path: &str) {
        for note in &mut self.draft.notes {
            if matches!(&note.target, Target::Lines { path: ReviewPath::Status(current), .. } if current == path)
            {
                note.freshness = Freshness::Stale;
            }
        }
    }

    /// Marks source notes stale when their path left the tracked file set.
    pub(in crate::app) fn mark_untracked_sources(&mut self, tracked: impl Fn(&str) -> bool) {
        for note in &mut self.draft.notes {
            if note
                .target
                .source_location()
                .is_some_and(|(path, _)| !tracked(path))
            {
                note.freshness = Freshness::Stale;
            }
        }
    }

    pub(in crate::app) fn reconcile_source(&mut self, path: &str, source: Option<&[String]>) {
        for note in &mut self.draft.notes {
            let Target::SourceLines {
                path: target_path,
                lines,
            } = &mut note.target
            else {
                continue;
            };
            if target_path != path {
                continue;
            }
            if let Some(range) = source.and_then(|source| lines.relocate(source)) {
                lines.range = range;
                note.freshness = Freshness::Current;
            } else {
                note.freshness = Freshness::Stale;
            }
        }
    }

    pub(in crate::app) fn reconcile(&mut self, path: &str, diff: &[(Side, u32, String)]) {
        for note in &mut self.draft.notes {
            let Target::Lines {
                path: ReviewPath::Status(current),
                lines,
            } = &mut note.target
            else {
                continue;
            };
            if current != path {
                continue;
            }
            if let Some(range) = lines.relocate(diff) {
                lines.range = range;
                note.freshness = Freshness::Current;
            } else if note.freshness == Freshness::Current {
                note.freshness = Freshness::Uncertain;
            }
        }
    }
}

pub(in crate::app) fn markdown(draft: &Draft) -> ReviewResult<String> {
    if draft.notes.is_empty() {
        return Err(Report::new(ReviewError::EmptyReview));
    }
    let mut output = String::from("## Review notes\n\n");
    for (number, note) in (1_usize..).zip(&draft.notes) {
        let target = note.target.markdown_label();
        let stale = if note.is_stale() { " (stale)" } else { "" };
        let text = note.text.trim().replace('\n', "\n   ");
        output.extend([
            number.to_string().as_str(),
            ". **",
            &target,
            stale,
            "** ",
            &text,
            "\n",
        ]);
    }
    Ok(output)
}

/// One-based line number for a zero-based row, unless it overflows `u32`.
pub(in crate::app) fn source_line(index: usize) -> Option<u32> {
    u32::try_from(index).ok()?.checked_add(1)
}
