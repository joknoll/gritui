//! Read-only branch comparison. The path list and each preview use the same tree entries,
//! even if either ref moves before a file is opened.
use grit_lib::{
    diff::{DiffEntry, TreeDiffOptions},
    refs::check_ref_format::RefNameRef,
    state::HeadState,
};
use rootcause::prelude::ResultExt;

use super::{
    FileDiff, RepositoryError, RepositoryResult, SessionTarget,
    diff::{append_file, diff_options, split_type_change},
    error::fail,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ComparisonFile(DiffEntry);

impl ComparisonFile {
    pub(crate) fn path(&self) -> &str {
        self.0.path()
    }

    pub(crate) fn status(&self) -> char {
        self.0.status.letter()
    }
}

pub(crate) struct ComparisonBounds {
    pub(crate) merge_base: String,
    pub(crate) head_name: String,
    pub(crate) head_tip: String,
}

pub(crate) struct Comparison {
    pub(crate) bounds: ComparisonBounds,
    pub(crate) files: Vec<ComparisonFile>,
}

pub(super) fn load(target: &SessionTarget, base: &str) -> RepositoryResult<Comparison> {
    let repo = target.open().context(RepositoryError::Operation(
        "opening branch comparison repository",
    ))?;
    let refs = repo.references();
    let walk = repo.revwalk();
    let reference =
        RefNameRef::new(base).context(RepositoryError::Operation("reading base branch name"))?;
    let base_tip = refs
        .resolve(reference)
        .and_then(|oid| walk.peel_to_commit(oid))
        .context(RepositoryError::Operation("resolving base branch"))
        .attach_with(|| base.to_owned())?;
    let head = refs
        .head()
        .context(RepositoryError::Operation("reading comparison HEAD"))?;
    let head_tip = head
        .oid()
        .ok_or_else(|| fail("HEAD has no commit to review"))?;
    let head_name = match &head {
        HeadState::Branch { short_name, .. } => short_name.clone(),
        HeadState::Detached { .. } => "detached HEAD".into(),
        HeadState::Invalid => return Err(fail("HEAD has no commit to review")),
    };
    let merge_base =
        walk.merge_base_for_diff(base_tip, *head_tip)
            .context(RepositoryError::Operation(
                "finding branch comparison merge base",
            ))?;
    let entries = repo
        .diff()
        .commits(&merge_base, head_tip, &TreeDiffOptions::default())
        .context(RepositoryError::Operation("listing branch changes"))?
        .entries;
    Ok(Comparison {
        bounds: ComparisonBounds {
            merge_base: merge_base.to_string(),
            head_name,
            head_tip: head_tip.to_string(),
        },
        files: entries.into_iter().map(ComparisonFile).collect(),
    })
}

pub(super) fn load_file(
    target: &SessionTarget,
    file: ComparisonFile,
) -> RepositoryResult<FileDiff> {
    let repo = target
        .open()
        .context(RepositoryError::Operation("opening branch diff repository"))?;
    let path = crate::paths::stored_path_label(file.path()).into_owned();
    let files = repo
        .diff()
        .structured(split_type_change(file.0).collect(), &diff_options())
        .context(RepositoryError::Operation("loading branch file diff"))
        .attach(path)?;
    let mut diff = FileDiff::default();
    for file in files {
        append_file(
            &mut diff,
            file.old_size,
            file.new_size,
            &file.structured.hunks,
        )?;
    }
    Ok(diff)
}
