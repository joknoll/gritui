/// The order and discriminants are part of the diff snapshot hash.
#[derive(Copy, Clone, Default, PartialEq, Eq, Hash, Debug)]
pub enum DiffLineType {
    #[default]
    None,
    Header,
    Add,
    Delete,
}

#[derive(Default, Clone, Hash, Debug)]
pub struct DiffLine {
    pub content: Box<str>,
    pub line_type: DiffLineType,
    pub position: DiffLinePosition,
}

#[derive(Clone, Copy, Default, Hash, Debug, PartialEq, Eq)]
pub struct DiffLinePosition {
    pub old_lineno: Option<u32>,
    pub new_lineno: Option<u32>,
}

#[derive(Default, Clone, Hash, Debug)]
pub struct Hunk {
    /// Header identity used by both partial edits and review anchors.
    pub header_hash: u64,
    pub lines: Vec<DiffLine>,
}

/// Keep field order and types aligned with the existing display snapshot hash.
#[derive(Default, Clone, Hash, Debug)]
pub struct FileDiff {
    pub hunks: Vec<Hunk>,
    pub lines: usize,
    pub untracked: bool,
    pub sizes: (u64, u64),
    pub size_delta: i64,
}

#[derive(Copy, Clone, Hash, PartialEq, Eq, Debug)]
pub enum StatusItemType {
    New,
    Modified,
    Deleted,
    Renamed,
    Typechange,
    Conflicted,
}

#[derive(Clone, Hash, PartialEq, Eq, Debug)]
pub struct StatusItem {
    /// Repository-relative storage key, not the display label or an OS path.
    pub path: String,
    pub status: StatusItemType,
}
