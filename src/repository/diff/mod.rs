//! The single-file diff the app displays, and how Grit's structured hunks become it.
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

use grit_lib::{
    diff::{
        DiffEntry, DiffOptions, DiffStatus, RenameDetection,
        structured::{StructuredHunk, StructuredLineKind, format_hunk_range},
    },
    objects::{FileMode, ObjectId},
};
use rootcause::prelude::ResultExt;

use super::{RepositoryError, RepositoryResult, error::fail};

pub(super) mod tree;

pub(crate) use tree::HistoryFile;

/// The order and discriminants are part of the diff snapshot hash.
#[derive(Copy, Clone, Default, PartialEq, Hash, Debug)]
pub(crate) enum DiffLineType {
    #[default]
    None,
    Header,
    Add,
    Delete,
}

#[derive(Default, Clone, Hash, Debug)]
pub(crate) struct DiffLine {
    pub(crate) content: Box<str>,
    pub(crate) line_type: DiffLineType,
    pub(crate) position: DiffLinePosition,
}

#[derive(Clone, Copy, Default, Hash, Debug, PartialEq)]
pub(crate) struct DiffLinePosition {
    pub(crate) old_lineno: Option<u32>,
    pub(crate) new_lineno: Option<u32>,
}

#[derive(Clone, Hash, Debug)]
pub(crate) struct Hunk {
    /// Header identity that ties a partial edit to the hunk that was shown.
    pub(crate) header_hash: u64,
    pub(crate) lines: Vec<DiffLine>,
}

/// Keep field order and types aligned with the existing display snapshot hash.
#[derive(Default, Clone, Hash)]
pub(crate) struct FileDiff {
    pub(crate) hunks: Vec<Hunk>,
    pub(crate) lines: usize,
    pub(crate) untracked: bool,
    pub(crate) sizes: (u64, u64),
    pub(crate) size_delta: i64,
}

impl FileDiff {
    /// Every line in display order, hunk headers included.
    pub(crate) fn diff_lines(&self) -> impl Iterator<Item = &DiffLine> {
        self.hunks.iter().flat_map(|hunk| &hunk.lines)
    }

    /// Every line in display order with the index of its hunk.
    pub(crate) fn lines_with_hunk(&self) -> impl Iterator<Item = (&DiffLine, usize)> {
        self.hunks
            .iter()
            .enumerate()
            .flat_map(|(index, hunk)| hunk.lines.iter().map(move |line| (line, index)))
    }
}

/// Git shows a type change as a deletion followed by an addition.
pub(in crate::repository) fn split_type_change(
    mut entry: DiffEntry,
) -> impl Iterator<Item = DiffEntry> {
    // The last delta also supplies the displayed sizes, like the old single-path reader.
    if entry.status != DiffStatus::TypeChanged {
        return [Some(entry), None].into_iter().flatten();
    }
    let mut removed = entry.clone();
    removed.status = DiffStatus::Deleted;
    removed.new_path = None;
    removed.new_mode = FileMode::ABSENT;
    removed.new_oid = ObjectId::zero();
    entry.status = DiffStatus::Added;
    entry.old_path = None;
    entry.old_mode = FileMode::ABSENT;
    entry.old_oid = ObjectId::zero();
    [Some(removed), Some(entry)].into_iter().flatten()
}

pub(super) fn diff_options() -> DiffOptions {
    DiffOptions::default()
        .with_renames(RenameDetection::Off)
        .with_indent_heuristic(false)
        .with_word_level_inline(false)
}

pub(super) fn append_file(
    out: &mut FileDiff,
    old_size: u64,
    new_size: u64,
    hunks: &[StructuredHunk],
) -> RepositoryResult<()> {
    out.size_delta = new_size
        .checked_signed_diff(old_size)
        .ok_or_else(|| fail("reading diff size delta"))?;
    out.sizes = (old_size, new_size);
    for hunk in hunks {
        let hunk = display_hunk(hunk)?;
        out.lines = out
            .lines
            .checked_add(hunk.lines.len())
            .ok_or_else(|| fail("counting diff lines"))?;
        out.hunks.push(hunk);
    }
    Ok(())
}

fn display_hunk(hunk: &StructuredHunk) -> RepositoryResult<Hunk> {
    let number = |value: usize| {
        u32::try_from(value).context(RepositoryError::Operation("reading diff coordinates"))
    };
    // Partial edits identify a hunk by the hash of its four unified coordinates.
    let mut hasher = DefaultHasher::new();
    (
        number(hunk.old_start)?,
        number(hunk.old_lines)?,
        number(hunk.new_start)?,
        number(hunk.new_lines)?,
    )
        .hash(&mut hasher);
    let mut header = format!(
        "@@ -{} +{} @@",
        format_hunk_range(hunk.old_start, hunk.old_lines),
        format_hunk_range(hunk.new_start, hunk.new_lines)
    );
    if let Some(context) = &hunk.context {
        header.push(' ');
        header.push_str(context);
    }
    let mut lines = vec![DiffLine {
        line_type: DiffLineType::Header,
        content: header.into(),
        ..DiffLine::default()
    }];
    for line in &hunk.lines {
        let line_type = match line.kind {
            StructuredLineKind::Context => DiffLineType::None,
            StructuredLineKind::Add => DiffLineType::Add,
            StructuredLineKind::Del => DiffLineType::Delete,
        };
        let text: String = line
            .segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect();
        let position = DiffLinePosition {
            old_lineno: line.old.map(number).transpose()?,
            new_lineno: line.new.map(number).transpose()?,
        };
        lines.push(DiffLine {
            line_type,
            content: text.trim_matches(['\r', '\n']).into(),
            position,
        });
        if line.no_newline_at_eof {
            // The legacy display labels the newline change, not the preceding
            // content change. Keep its position so review anchors are unchanged.
            let line_type = match line.kind {
                StructuredLineKind::Context => DiffLineType::None,
                StructuredLineKind::Add => DiffLineType::Delete,
                StructuredLineKind::Del => DiffLineType::Add,
            };
            lines.push(DiffLine {
                line_type,
                content: "\\ No newline at end of file".into(),
                position,
            });
        }
    }
    Ok(Hunk {
        header_hash: hasher.finish(),
        lines,
    })
}
