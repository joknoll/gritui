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
    /// Header identity used by both partial edits and review anchors.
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
