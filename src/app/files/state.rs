use crate::app::{diff, keymap::Nav, text::TextInput};
use crate::highlight::StyledSpan;
use crate::report::error_summary;
use crate::repository::path::storage_string;
use crate::{
    paths::Tree,
    repository::{
        Command, DiffOrigin, FileDiff, RepositoryResult,
        files::{Content, FileCommit, Mode, Request, Source},
    },
};

#[derive(Default)]
pub(in crate::app) struct FileFinder {
    pub(in crate::app) query: TextInput,
    pub(in crate::app) matches: Vec<Vec<u8>>,
    pub(in crate::app) selected: usize,
}

impl FileFinder {
    pub(super) fn refilter(&mut self, tree: &Tree<()>, preserve_selection: bool) {
        let query = self.query.text().to_lowercase();
        let matches: Vec<_> = tree
            .file_paths()
            .filter(|path| {
                query.is_empty()
                    || crate::repository::path::byte_path_label(path)
                        .to_lowercase()
                        .contains(&query)
            })
            .map(<[u8]>::to_vec)
            .collect();
        self.selected = if preserve_selection {
            self.matches
                .get(self.selected)
                .and_then(|path| matches.binary_search(path).ok())
                .unwrap_or_else(|| self.selected.min(matches.len().saturating_sub(1)))
        } else {
            0
        };
        self.matches = matches;
    }
}

pub(in crate::app) struct State {
    pub(in crate::app) tree: Tree<()>,
    pub(in crate::app) request: Request,
    pub(in crate::app) source_focus: bool,
    pub(in crate::app) visual: Option<usize>,
    preview: Preview,
    cursor: PreviewCursor,
    history_cursor: RowCursor,
    last_accepted_history_revision: u64,
}

/// Exact tree path, and storage key that diff commands and review targets use.
struct SelectedPath {
    raw: Vec<u8>,
    stored: String,
}

impl SelectedPath {
    fn new(raw: Vec<u8>) -> Self {
        let stored = storage_string(&raw);
        Self { raw, stored }
    }
}

enum Preview {
    LoadingTrackedFiles,
    Loading,
    Empty,
    Unavailable {
        path: Option<SelectedPath>,
        message: String,
    },
    Source(LoadedSource),
    History(LoadedHistory),
}

pub(in crate::app) struct LoadedSource {
    path: SelectedPath,
    pub(in crate::app) source: Source,
    pub(in crate::app) syntax: Vec<Vec<StyledSpan>>,
}

struct LoadedHistory {
    path: SelectedPath,
    entries: Vec<FileCommit>,
    diff: HistoryDiff,
}

#[derive(Default)]
enum HistoryDiff {
    #[default]
    Empty,
    QueueDenied,
    Queued(HistoryDiffRequest),
    Ready(LoadedHistoryDiff),
    Failed {
        request: HistoryDiffRequest,
        message: String,
    },
}

pub(in crate::app) struct LoadedHistoryDiff {
    request: HistoryDiffRequest,
    pub(in crate::app) file: FileDiff,
    pub(in crate::app) syntax: Vec<Vec<StyledSpan>>,
}

pub(super) struct HistoryDiffRequest {
    revision: u64,
    id: String,
    path: String,
}

impl HistoryDiffRequest {
    pub(super) fn command(&self) -> Command {
        Command::CommitFileDiff {
            origin: DiffOrigin::FileHistory,
            revision: self.revision,
            id: self.id.clone(),
            path: self.path.clone(),
        }
    }

    fn matches(&self, revision: u64, id: &str, path: &str) -> bool {
        self.revision == revision && self.id == id && self.path == path
    }

    fn commit(&self) -> (&str, &str) {
        (&self.id, &self.path)
    }
}

#[derive(Default)]
struct RowCursor(usize);

impl RowCursor {
    fn select(&mut self, row: usize, len: usize) -> bool {
        let row = row.min(len.saturating_sub(1));
        std::mem::replace(&mut self.0, row) != row
    }
}

/// Source and history diff share viewport; history list has its own row cursor.
#[derive(Default)]
struct PreviewCursor {
    row: RowCursor,
    column: usize,
}

impl State {
    pub(in crate::app) fn new() -> Self {
        Self {
            tree: Tree::with_natural_order(),
            request: Request {
                revision: 0,
                path: None,
                mode: Mode::Source,
            },
            source_focus: false,
            visual: None,
            preview: Preview::LoadingTrackedFiles,
            cursor: PreviewCursor::default(),
            history_cursor: RowCursor::default(),
            last_accepted_history_revision: 0,
        }
    }

    pub(in crate::app) fn reload(&mut self) -> Request {
        self.request.revision = self.request.revision.wrapping_add(1);
        self.request.path = self
            .tree
            .selected_file()
            .map(|(path, ())| path.to_vec())
            .or_else(|| self.selected_path().map(|path| path.raw.clone()));
        self.preview = Preview::Loading;
        self.visual = None;
        self.request.clone()
    }

    pub(super) fn deselect(&mut self) {
        self.request.revision = self.request.revision.wrapping_add(1);
        self.preview = Preview::Empty;
    }

    pub(in crate::app) fn load(&mut self, path: Vec<u8>, content: Content) {
        let path = SelectedPath::new(path);
        self.preview = match content {
            Content::Source(source) => Preview::Source(LoadedSource {
                path,
                source,
                syntax: Vec::new(),
            }),
            Content::History(entries) => Preview::History(LoadedHistory {
                path,
                entries,
                diff: HistoryDiff::Empty,
            }),
            Content::Unavailable(message) => Preview::Unavailable {
                path: Some(path),
                message,
            },
        };
    }

    pub(super) fn load_failed(&mut self, message: String) {
        self.preview = Preview::Unavailable {
            path: None,
            message,
        };
    }

    pub(super) fn show_empty(&mut self) {
        self.preview = Preview::Empty;
    }

    const fn selected_path(&self) -> Option<&SelectedPath> {
        match &self.preview {
            Preview::Source(loaded) => Some(&loaded.path),
            Preview::History(loaded) => Some(&loaded.path),
            Preview::Unavailable { path, .. } => path.as_ref(),
            Preview::LoadingTrackedFiles | Preview::Loading | Preview::Empty => None,
        }
    }

    pub(in crate::app) fn path(&self) -> Option<&str> {
        self.selected_path().map(|path| path.stored.as_str())
    }

    pub(in crate::app) fn message(&self) -> Option<&str> {
        match &self.preview {
            Preview::LoadingTrackedFiles => Some("Loading tracked files"),
            Preview::Loading => Some("Loading"),
            Preview::Empty => Some("Select a tracked file"),
            Preview::Unavailable { message, .. } => Some(message),
            Preview::Source(_) | Preview::History(_) => None,
        }
    }

    pub(in crate::app) const fn source(&self) -> Option<&LoadedSource> {
        let Preview::Source(loaded) = &self.preview else {
            return None;
        };
        Some(loaded)
    }

    pub(in crate::app) fn apply_source_syntax(
        &mut self,
        request: &Request,
        path: &[u8],
        snapshot: u64,
        syntax: Vec<Vec<StyledSpan>>,
    ) -> bool {
        let Preview::Source(loaded) = &mut self.preview else {
            return false;
        };
        if *request != self.request || loaded.path.raw != path || loaded.source.snapshot != snapshot
        {
            return false;
        }
        loaded.syntax = syntax;
        true
    }

    pub(in crate::app) fn history_entries(&self) -> &[FileCommit] {
        let Preview::History(loaded) = &self.preview else {
            return &[];
        };
        &loaded.entries
    }

    /// Commit and stored path selected in history list, even without loaded diff.
    pub(in crate::app) fn selected_history_commit(&self) -> Option<(&str, &str)> {
        if self.request.mode != Mode::History {
            return None;
        }
        let Preview::History(loaded) = &self.preview else {
            return None;
        };
        let entry = loaded.entries.get(self.history_selected())?;
        Some((&entry.id, &loaded.path.stored))
    }

    pub(in crate::app) const fn history_diff(&self) -> Option<&LoadedHistoryDiff> {
        let Preview::History(history) = &self.preview else {
            return None;
        };
        let HistoryDiff::Ready(loaded) = &history.diff else {
            return None;
        };
        Some(loaded)
    }

    pub(in crate::app) fn history_error(&self) -> Option<&str> {
        let Preview::History(loaded) = &self.preview else {
            return None;
        };
        match &loaded.diff {
            HistoryDiff::QueueDenied => Some("Repository queue full; press R to retry"),
            HistoryDiff::Failed { request, message }
                if Some(request.commit()) == self.selected_history_commit() =>
            {
                Some(message)
            }
            HistoryDiff::Empty
            | HistoryDiff::Queued(_)
            | HistoryDiff::Ready(_)
            | HistoryDiff::Failed { .. } => None,
        }
    }

    pub(super) fn prepare_history_diff(&mut self) -> Option<HistoryDiffRequest> {
        self.visual = None;
        self.reset_preview_cursor();
        if let Preview::History(loaded) = &mut self.preview {
            // New selection retires old target even if command cannot be queued.
            loaded.diff = HistoryDiff::Empty;
        }
        let (id, path) = self.selected_history_commit()?;
        Some(HistoryDiffRequest {
            revision: self.last_accepted_history_revision.wrapping_add(1),
            id: id.into(),
            path: path.into(),
        })
    }

    pub(super) fn record_history_dispatch(&mut self, request: HistoryDiffRequest, accepted: bool) {
        if let Preview::History(loaded) = &mut self.preview {
            if accepted {
                self.last_accepted_history_revision = request.revision;
                loaded.diff = HistoryDiff::Queued(request);
            } else {
                loaded.diff = HistoryDiff::QueueDenied;
            }
        }
    }

    pub(super) fn finish_history_diff(
        &mut self,
        revision: u64,
        id: &str,
        path: &str,
        result: RepositoryResult<FileDiff>,
    ) -> bool {
        if self.selected_history_commit() != Some((id, path)) {
            return false;
        }
        let Preview::History(loaded) = &mut self.preview else {
            return false;
        };
        loaded.diff = match std::mem::take(&mut loaded.diff) {
            HistoryDiff::Queued(request) if request.matches(revision, id, path) => match result {
                Ok(file) => HistoryDiff::Ready(LoadedHistoryDiff {
                    request,
                    file,
                    syntax: Vec::new(),
                }),
                Err(error) => HistoryDiff::Failed {
                    request,
                    message: error_summary(&error),
                },
            },
            previous @ (HistoryDiff::Empty
            | HistoryDiff::Queued(_)
            | HistoryDiff::Ready(_)
            | HistoryDiff::Failed { .. }
            | HistoryDiff::QueueDenied) => {
                loaded.diff = previous;
                return false;
            }
        };
        true
    }

    pub(in crate::app) fn apply_history_syntax(
        &mut self,
        revision: u64,
        id: &str,
        path: &str,
        syntax: Vec<Vec<StyledSpan>>,
    ) -> bool {
        if self.selected_history_commit() != Some((id, path)) {
            return false;
        }
        let Preview::History(LoadedHistory {
            diff: HistoryDiff::Ready(loaded),
            ..
        }) = &mut self.preview
        else {
            return false;
        };
        if !loaded.request.matches(revision, id, path) {
            return false;
        }
        loaded.syntax = syntax;
        true
    }

    pub(in crate::app) const fn preview_len(&self) -> usize {
        if let Some(loaded) = self.source() {
            return loaded.source.lines.len();
        }
        if let Some(loaded) = self.history_diff() {
            return loaded.file.lines;
        }
        0
    }

    pub(in crate::app) const fn selected(&self) -> usize {
        self.cursor.row.0
    }

    pub(in crate::app) fn set_selected(&mut self, row: usize) {
        self.cursor.row.select(row, self.preview_len());
    }

    pub(in crate::app) const fn horizontal(&self) -> usize {
        self.cursor.column
    }

    /// Files keeps no line widths, so sideways scroll has no limit.
    pub(super) fn scroll_preview(&mut self, nav: Nav) {
        diff::move_viewport(nav, &mut 0, &mut self.cursor.column, 0, usize::MAX);
    }

    pub(super) fn reset_preview_cursor(&mut self) {
        self.cursor = PreviewCursor::default();
    }

    pub(in crate::app) const fn history_selected(&self) -> usize {
        self.history_cursor.0
    }

    pub(super) fn set_history_selected(&mut self, row: usize) -> bool {
        self.history_cursor
            .select(row, self.history_entries().len())
    }
}
