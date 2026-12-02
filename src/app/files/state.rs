use crate::highlight::StyledSpan;
use crate::{
    path_tree::Tree,
    repository::{
        FileDiff,
        tracked_file::{Content, Mode, Request},
    },
};
use grit_lib::repo_relpath::storage_bytes;

pub(in crate::app) struct State {
    pub(in crate::app) tree: Tree<()>,
    pub(in crate::app) request: Request,
    // Storage key for loaded content and persisted review targets, not the tree path.
    pub(in crate::app) path: Option<String>,
    pub(in crate::app) content: Content,
    pub(in crate::app) syntax: Vec<Vec<StyledSpan>>,
    pub(in crate::app) selected: usize,
    pub(in crate::app) horizontal: usize,
    pub(in crate::app) source_focus: bool,
    pub(in crate::app) visual: Option<usize>,
    pub(in crate::app) pending_g: bool,
    pub(in crate::app) history_selected: usize,
    pub(in crate::app) history_diff: Option<FileDiff>,
    pub(in crate::app) history_syntax: Vec<Vec<StyledSpan>>,
    pub(in crate::app) history_diff_revision: u64,
    pub(in crate::app) history_error: Option<String>,
}

impl State {
    pub(in crate::app) fn new() -> Self {
        Self {
            history_selected: 0,
            history_diff: None,
            history_syntax: Vec::new(),
            history_diff_revision: 0,
            history_error: None,
            tree: Tree::default(),
            request: Request {
                revision: 0,
                path: None,
                mode: Mode::Source,
            },
            path: None,
            content: Content::Unavailable("Loading tracked files".into()),
            syntax: Vec::new(),
            selected: 0,
            horizontal: 0,
            source_focus: false,
            visual: None,
            pending_g: false,
        }
    }

    pub(in crate::app) fn reload(&mut self) -> Request {
        self.request.revision = self.request.revision.wrapping_add(1);
        self.request.path = self
            .tree
            .selected_file()
            .map(|(path, ())| path.to_vec())
            .or_else(|| {
                self.path
                    .as_deref()
                    .map(|path| storage_bytes(path).into_owned())
            });
        self.history_diff_revision = self.history_diff_revision.wrapping_add(1);
        self.history_diff = None;
        self.history_syntax.clear();
        self.history_error = None;
        self.path = None;
        self.content = Content::Unavailable("Loading".into());
        self.syntax.clear();
        self.visual = None;
        self.request.clone()
    }

    pub(in crate::app) fn len(&self) -> usize {
        match &self.content {
            Content::Source(source) => source.lines.len(),
            Content::History(rows) => rows.len(),
            Content::Blame(rows) => rows.len(),
            Content::Unavailable(_) => 0,
        }
    }
}
