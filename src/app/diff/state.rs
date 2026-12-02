use crate::{
    highlight::StyledSpan,
    repository::{
        DiffKey, DiffLinePosition, DiffLineType, DiscardApproval, FileDiff, StageSnapshot,
    },
};

/// The Status diff pane: which file diff is shown, where the cursor is, and what it may stage.
#[derive(Default)]
pub(in crate::app) struct DiffState {
    pub(in crate::app) key: Option<DiffKey>,
    pub(in crate::app) file: Option<FileDiff>,
    pub(in crate::app) staged: bool,
    pub(in crate::app) selected: usize,
    pub(in crate::app) horizontal: u16,
    pub(in crate::app) max_width: usize,
    pub(in crate::app) visual_anchor: Option<usize>,
    pub(in crate::app) fullscreen: bool,
    pub(in crate::app) syntax: Vec<Vec<StyledSpan>>,
    pub(in crate::app) emphasis: Vec<Vec<(usize, usize)>>,
    pub(in crate::app) stage_snapshot: Option<(u64, StageSnapshot)>,
    pub(in crate::app) discard_approval: Option<DiscardApproval>,
    pub(in crate::app) discard_confirmation: bool,
}

impl DiffState {
    /// Shows `key` from the top, dropping the previous file's content and decorations.
    pub(in crate::app) fn open(&mut self, key: Option<DiffKey>) {
        self.file = None;
        self.key = key;
        self.syntax.clear();
        self.emphasis.clear();
        self.selected = 0;
        self.horizontal = 0;
        self.visual_anchor = None;
    }
}

/// The diff row under the cursor, as staging and discarding see it.
pub(in crate::app) enum DiffRow {
    Header(u64),
    Line(DiffLinePosition, DiffLineType),
}
