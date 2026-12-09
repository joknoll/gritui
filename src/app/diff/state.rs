use crate::{
    app::{diff, keymap::Nav, review::ReviewPath},
    highlight::StyledSpan,
    repository::{
        DiffKey, DiffLinePosition, DiffLineType, DiscardApproval, FileDiff, StageSnapshot,
        StatusDiffRequest,
    },
};

/// The preview pane shared by Status and History.
#[derive(Default)]
pub(in crate::app) struct DiffState {
    pub(in crate::app) preview: DiffPreview,
    pub(in crate::app) status_revision: u64,
    pub(in crate::app) staged: bool,
    pub(in crate::app) selected: usize,
    pub(in crate::app) horizontal: usize,
    pub(in crate::app) visual_anchor: Option<usize>,
    pub(in crate::app) fullscreen: bool,
}

#[derive(Default)]
pub(in crate::app) enum DiffPreview {
    #[default]
    Empty,
    LoadingStatus {
        request: StatusDiffRequest,
        previous: Option<Box<LoadedDiff>>,
    },
    UnavailableStatus(DiffKey),
    Loaded(Box<LoadedDiff>),
}

pub(in crate::app) struct LoadedDiff {
    pub(in crate::app) target: DiffTarget,
    pub(in crate::app) file: FileDiff,
    pub(in crate::app) syntax: Vec<Vec<StyledSpan>>,
    pub(in crate::app) emphasis: Vec<Vec<(usize, usize)>>,
    pub(in crate::app) max_width: usize,
}

pub(in crate::app) enum DiffTarget {
    Status {
        request: StatusDiffRequest,
        stage_snapshot: Option<StageSnapshot>,
        discard_approval: Option<DiscardApproval>,
    },
    Commit {
        revision: u64,
        id: String,
        path: String,
    },
}

impl DiffPreview {
    pub(in crate::app) fn loaded(target: DiffTarget, file: FileDiff) -> Self {
        Self::Loaded(Box::new(LoadedDiff {
            target,
            emphasis: diff::prepare_emphasis(&file),
            max_width: diff::max_line_width(&file),
            file,
            syntax: Vec::new(),
        }))
    }
}

impl LoadedDiff {
    pub(in crate::app) const fn commit_revision(&self) -> Option<u64> {
        match self.target {
            DiffTarget::Commit { revision, .. } => Some(revision),
            DiffTarget::Status { .. } => None,
        }
    }

    pub(in crate::app) fn commit(&self) -> Option<(&str, &str)> {
        match &self.target {
            DiffTarget::Commit { id, path, .. } => Some((id, path)),
            DiffTarget::Status { .. } => None,
        }
    }
}

impl DiffState {
    /// Changes the preview target and returns the viewport to the top.
    pub(in crate::app) fn open(&mut self, preview: DiffPreview) {
        self.preview = preview;
        self.reset_position();
    }

    pub(in crate::app) fn begin_status_request(&mut self, request: StatusDiffRequest) {
        let previous = if self.status_key() == Some(&request.key) {
            match std::mem::take(&mut self.preview) {
                DiffPreview::Loaded(diff) => Some(diff),
                DiffPreview::LoadingStatus { previous, .. } => previous,
                DiffPreview::Empty | DiffPreview::UnavailableStatus(_) => None,
            }
        } else {
            self.reset_position();
            None
        };
        self.status_revision = request.revision;
        self.preview = DiffPreview::LoadingStatus { request, previous };
    }

    /// Installs reply to pending status request. Refreshing diff already shown keeps cursor,
    /// scroll and range where they still fit; other file starts at top.
    pub(in crate::app) fn install_status(&mut self, preview: DiffPreview) {
        let refreshed = matches!(
            self.preview,
            DiffPreview::LoadingStatus {
                previous: Some(_),
                ..
            }
        );
        self.preview = preview;
        if !refreshed {
            self.reset_position();
            return;
        }
        let (lines, width) = self.bounds();
        self.selected = self.selected.min(lines.saturating_sub(1));
        self.horizontal = self.horizontal.min(width);
        self.visual_anchor = self.visual_anchor.filter(|&anchor| anchor < lines);
    }

    pub(in crate::app) fn move_cursor(&mut self, nav: Nav) -> bool {
        let (lines, width) = self.bounds();
        diff::move_viewport(
            nav,
            &mut self.selected,
            &mut self.horizontal,
            lines.saturating_sub(1),
            width,
        )
    }

    /// Line count and widest line of shown diff.
    fn bounds(&self) -> (usize, usize) {
        self.loaded()
            .map_or((0, 0), |loaded| (loaded.file.lines, loaded.max_width))
    }

    /// Fullscreen shows only diff, so focus leaving it must end fullscreen.
    pub(in crate::app) const fn leave_fullscreen(&mut self) {
        self.fullscreen = false;
    }

    pub(in crate::app) const fn pending_status(&self) -> Option<&StatusDiffRequest> {
        match &self.preview {
            DiffPreview::LoadingStatus { request, .. } => Some(request),
            DiffPreview::Empty | DiffPreview::UnavailableStatus(_) | DiffPreview::Loaded(_) => None,
        }
    }

    pub(in crate::app) fn retire_status_request(&mut self) {
        if let DiffPreview::LoadingStatus { previous, .. } = &mut self.preview {
            self.preview = previous
                .take()
                .map_or(DiffPreview::Empty, DiffPreview::Loaded);
        }
    }

    const fn reset_position(&mut self) {
        self.selected = 0;
        self.horizontal = 0;
        self.visual_anchor = None;
    }

    pub(in crate::app) fn loaded(&self) -> Option<&LoadedDiff> {
        match &self.preview {
            DiffPreview::Loaded(loaded) => Some(loaded),
            DiffPreview::LoadingStatus { previous, .. } => previous.as_deref(),
            DiffPreview::Empty | DiffPreview::UnavailableStatus(_) => None,
        }
    }

    pub(in crate::app) fn loaded_mut(&mut self) -> Option<&mut LoadedDiff> {
        match &mut self.preview {
            DiffPreview::Loaded(loaded) => Some(loaded),
            DiffPreview::LoadingStatus { previous, .. } => previous.as_deref_mut(),
            DiffPreview::Empty | DiffPreview::UnavailableStatus(_) => None,
        }
    }

    pub(in crate::app) fn file(&self) -> Option<&FileDiff> {
        self.loaded().map(|loaded| &loaded.file)
    }

    pub(in crate::app) fn status_key(&self) -> Option<&DiffKey> {
        match &self.preview {
            DiffPreview::LoadingStatus { request, .. } => Some(&request.key),
            DiffPreview::UnavailableStatus(key) => Some(key),
            DiffPreview::Loaded(loaded) => match &loaded.target {
                DiffTarget::Status { request, .. } => Some(&request.key),
                DiffTarget::Commit { .. } => None,
            },
            DiffPreview::Empty => None,
        }
    }

    pub(in crate::app) fn review_path(&self) -> Option<ReviewPath> {
        if let Some(key) = self.status_key() {
            return Some(ReviewPath::Status(key.path.clone()));
        }
        let (id, path) = self.loaded()?.commit()?;
        Some(ReviewPath::Commit {
            id: id.into(),
            path: path.into(),
        })
    }
}

/// The diff row under the cursor, as staging and discarding see it.
pub(in crate::app) enum DiffRow {
    Header(u64),
    Line(DiffLinePosition, DiffLineType),
}
