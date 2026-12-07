//! The read-only changed-files view opened from History's branch picker.
use std::collections::HashMap;

use crate::highlight::StyledSpan;
use crate::paths::{Expansion, Tree};
use crate::repository::{
    Comparison, ComparisonBounds, ComparisonFile, FileDiff, path::storage_bytes,
};

#[cfg(test)]
mod tests;
mod update;

#[derive(Default)]
pub(in crate::app) struct BranchReview {
    pub(in crate::app) open: bool,
    pub(in crate::app) base: String,
    pub(in crate::app) bounds: Option<ComparisonBounds>,
    pub(in crate::app) error: Option<String>,
    pub(in crate::app) tree: Tree<ComparisonFile>,
    viewed: HashMap<String, ComparisonFile>,
    pub(in crate::app) diff_focus: bool,
    pub(in crate::app) preview: Option<Preview>,
    reload: bool,
    request: Option<u64>,
    /// A shared counter keeps late comparisons and previews from answering a later session.
    revision: u64,
}

pub(in crate::app) struct Preview {
    pub(in crate::app) file: ComparisonFile,
    pub(in crate::app) content: PreviewContent,
    pub(in crate::app) selected: usize,
    pub(in crate::app) horizontal: usize,
    revision: u64,
}

pub(in crate::app) enum PreviewContent {
    Loading,
    Failed(String),
    Loaded(Box<LoadedPreview>),
}

pub(in crate::app) struct LoadedPreview {
    pub(in crate::app) diff: FileDiff,
    pub(in crate::app) syntax: Vec<Vec<StyledSpan>>,
    pub(in crate::app) emphasis: Vec<Vec<(usize, usize)>>,
    max_width: usize,
}

impl BranchReview {
    pub(in crate::app) fn is_viewed(&self, file: &ComparisonFile) -> bool {
        self.viewed.get(file.path()) == Some(file)
    }

    pub(in crate::app) fn viewed_count(&self) -> usize {
        self.viewed.len()
    }

    pub(in crate::app) const fn refreshing(&self) -> bool {
        self.reload || self.request.is_some()
    }

    fn install(&mut self, comparison: Comparison) {
        if self
            .bounds
            .as_ref()
            .is_some_and(|old| old.head_name != comparison.bounds.head_name)
        {
            self.viewed.clear();
        }
        self.bounds = Some(comparison.bounds);
        self.error = None;

        let mut previously_viewed = std::mem::take(&mut self.viewed);
        let first = comparison
            .files
            .first()
            .map(|file| storage_bytes(file.path()).into_owned());
        self.tree.replace(
            comparison.files.into_iter().map(|file| {
                let path = file.path();
                // Equality includes object IDs, mode bits and both exact path names. Ref movement
                // alone does not force the user to reread an unchanged file diff.
                if let Some(viewed) = previously_viewed.remove(path)
                    && viewed == file
                {
                    self.viewed.insert(path.to_owned(), viewed);
                }
                (storage_bytes(path).into_owned(), file)
            }),
            Expansion::Expanded,
        );
        if self.tree.selected_file().is_none()
            && let Some(path) = first
        {
            self.tree.select_file(&path);
        }
        if self.preview.as_ref().is_some_and(|p| {
            matches!(p.content, PreviewContent::Failed(_))
                || self
                    .tree
                    .selected_file()
                    .is_none_or(|(_, file)| *file != p.file)
        }) {
            self.preview = None;
        }
        if self.tree.file_count() == 0 {
            self.diff_focus = false;
        }
    }

    fn toggle_viewed(&mut self) -> bool {
        let Some((_, file)) = self.tree.selected_file().filter(|_| self.bounds.is_some()) else {
            return false;
        };
        if self.viewed.remove(file.path()).is_none() {
            self.viewed.insert(file.path().to_owned(), file.clone());
        }
        true
    }
}
