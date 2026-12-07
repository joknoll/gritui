mod source;
#[cfg(test)]
mod tests;
mod update;

pub(in crate::app) struct SourcePane {
    revision: u64,
    parent: bool,
    id: String,
    pub(in crate::app) path: String,
    pub(in crate::app) row: usize,
    pub(in crate::app) column: usize,
    pub(in crate::app) content: SourceContent,
}

pub(in crate::app) enum SourceContent {
    Loading,
    Error(String),
    Loaded {
        lines: Vec<String>,
        syntax: Vec<Vec<crate::highlight::StyledSpan>>,
    },
}

impl SourcePane {
    pub(in crate::app) fn label(&self) -> String {
        let role = if self.parent { "Parent" } else { "Commit" };
        format!("{role} {}", self.id)
    }
    pub(in crate::app) fn lines(&self) -> Option<&[String]> {
        if let SourceContent::Loaded { lines, .. } = &self.content {
            Some(lines)
        } else {
            None
        }
    }
    pub(in crate::app) fn syntax(&self, index: usize) -> &[crate::highlight::StyledSpan] {
        if let SourceContent::Loaded { syntax, .. } = &self.content {
            syntax.get(index).map_or_default(Vec::as_slice)
        } else {
            &[]
        }
    }
    pub(in crate::app) fn message(&self) -> &str {
        match &self.content {
            SourceContent::Loading => "Loading source…",
            SourceContent::Error(error) => error,
            SourceContent::Loaded { .. } => "Empty file",
        }
    }
}

impl DetailState {
    pub(in crate::app) const fn source_open(&self) -> bool {
        self.source.is_some()
    }
}

#[derive(Default)]
pub(in crate::app) struct DetailState {
    source_revision: u64,
    pub(in crate::app) source: Option<SourcePane>,
    pub(in crate::app) tree: crate::paths::Tree<char>,
    pub(in crate::app) open: bool,
    pub(in crate::app) focus: HistoryFocus,
    pub(in crate::app) diff_request: Option<DiffRequest>,
    /// The last revision a commit file diff request was accepted under.
    pub(in crate::app) diff_revision: u64,
    pub(in crate::app) id: Option<String>,
    pub(in crate::app) commit_scroll: usize,
}

/// The commit file diff the worker accepted for the History detail. Only the reply carrying
/// its revision answers it, so selecting a file again cannot be answered by an older request.
#[derive(Clone, Debug)]
pub(in crate::app) struct DiffRequest {
    pub(in crate::app) revision: u64,
    pub(in crate::app) generation: u64,
    pub(in crate::app) id: String,
    pub(in crate::app) path: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) enum HistoryFocus {
    #[default]
    Files,
    Diff,
    Commit,
}
