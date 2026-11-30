use std::path::Path;

use grit_lib::{
    command_runner::hooks::HookResult,
    objects::ObjectId,
    porcelain::revert::{PreparedRevert, guard_plain_edited_commit},
    porcelain::{
        CommitError,
        commit::{
            EditedCommitRefHooks, EditorCommitHook, record_edited_revert,
            record_edited_staged_commit, run_editor_commit_hook,
        },
    },
    repo::Repository,
};
use rootcause::{Report, prelude::ResultExt};

use super::{RepositoryError, RepositoryResult, discovery::discover};

pub(in crate::repository) struct PreparedCommit {
    pub(in crate::repository) expected_amend: Option<ObjectId>,
    pub(in crate::repository) message: String,
    pub(in crate::repository) warning: Option<String>,
}

pub(in crate::repository) fn prepare(
    root: &Path,
    amend: bool,
    output: &mut dyn FnMut(Vec<u8>),
) -> RepositoryResult<PreparedCommit> {
    let repo = discover(root).context(RepositoryError::Operation("opening commit repository"))?;
    super::revert::guard_unmanaged_revert(&repo)?;
    guard_plain_edited_commit(&repo)
        .context(RepositoryError::Operation("checking operation markers"))?;
    let (expected_amend, mut message) = if amend {
        let oid = repo
            .head_commit()
            .context(RepositoryError::Operation("reading amend HEAD"))?;
        let commit = repo
            .objects()
            .read_commit(&oid)
            .context(RepositoryError::Operation("reading amend message"))?;
        let message = String::from_utf8_lossy(
            commit
                .raw_message
                .as_deref()
                .unwrap_or(commit.message.as_bytes()),
        );
        let message = message.trim().lines().collect::<Vec<_>>().join("\n");
        (Some(oid), message)
    } else {
        (None, String::new())
    };
    let phase = EditorCommitHook::PrepareMessage {
        message: &mut message,
        amend: expected_amend,
    };
    let name = phase.name().as_str();
    let warning = hook(&repo, phase, output)?.map(|detail| format!("{name}: {detail}"));
    Ok(PreparedCommit {
        expected_amend,
        message,
        warning,
    })
}

pub(in crate::repository) fn submit(
    root: &Path,
    expected_amend: Option<ObjectId>,
    message: &str,
    output: &mut dyn FnMut(Vec<u8>),
) -> RepositoryResult<()> {
    let repo = discover(root).context(RepositoryError::Operation("opening commit repository"))?;
    super::revert::guard_unmanaged_revert(&repo)?;
    guard_plain_edited_commit(&repo)
        .context(RepositoryError::Operation("checking operation markers"))?;
    checked_hook(&repo, EditorCommitHook::PreCommit, output)?;
    let mut message = prettify(&repo, message)?;
    checked_hook(&repo, EditorCommitHook::CommitMessage(&mut message), output)?;
    // Legacy commit/amend publish refs without running a reference-transaction hook.
    record_edited_staged_commit(&repo, &message, expected_amend, EditedCommitRefHooks::Skip)
        .map_err(record_error)?;
    checked_hook(&repo, EditorCommitHook::PostCommit, output)
}

pub(super) fn prepare_revert_message(
    repo: &Repository,
    message: &mut String,
    output: &mut dyn FnMut(Vec<u8>),
) -> RepositoryResult<Option<String>> {
    hook(
        repo,
        EditorCommitHook::PrepareRevertMessage(message),
        output,
    )
    .map(|warning| warning.map(|text| format!("prepare-commit-msg: {text}")))
}

pub(super) fn submit_revert(
    repo: &Repository,
    operation: &PreparedRevert,
    tree: ObjectId,
    message: &str,
    output: &mut dyn FnMut(Vec<u8>),
) -> RepositoryResult<Option<String>> {
    if operation
        .staged_tree(repo)
        .context(RepositoryError::Operation("checking staged revert"))?
        != tree
    {
        return Err(Report::new(RepositoryError::Operation(
            "staged revert changed; close and reopen the editor to review it",
        )));
    }
    checked_hook(repo, EditorCommitHook::PreCommit, output)?;
    let mut message = prettify(repo, message)?;
    checked_hook(repo, EditorCommitHook::CommitMessage(&mut message), output)?;
    let recorded = record_edited_revert(repo, &message, operation.commit_expectation(tree))
        .map_err(record_error)?;
    let cleanup = recorded.cleanup_error.map(|error| {
        format!(
            "Revert committed as {}, but marker cleanup failed: {error}",
            recorded.oid.to_hex()
        )
    });
    let post = checked_hook(repo, EditorCommitHook::PostCommit, output).err();
    if let Some(error) = &post {
        output(
            format!(
                "Revert committed; post-commit failed: {}\n",
                crate::errors::concise(error)
            )
            .into_bytes(),
        );
    }
    Ok(cleanup.or_else(|| {
        post.map(|error| {
            format!(
                "Revert committed; post-commit failed: {}",
                crate::errors::concise(&error)
            )
        })
    }))
}

fn record_error(err: grit_lib::error::Error) -> Report<RepositoryError> {
    let signing_detail = match &err {
        grit_lib::error::Error::Commit(CommitError::Signing {
            program, stderr, ..
        }) => Some(format!("{program}: {stderr}")),
        _ => None,
    };
    let report = Report::<grit_lib::error::Error>::new(err)
        .context(RepositoryError::Operation("recording staged commit"));
    if let Some(detail) = signing_detail {
        report.attach(detail)
    } else {
        report
    }
}

fn checked_hook(
    repo: &Repository,
    phase: EditorCommitHook<'_>,
    output: &mut dyn FnMut(Vec<u8>),
) -> RepositoryResult<()> {
    let name = phase.name().as_str();
    match hook(repo, phase, output)? {
        Some(detail) => Err(Report::new(RepositoryError::CommitHook { name, detail })),
        None => Ok(()),
    }
}

fn hook(
    repo: &Repository,
    phase: EditorCommitHook<'_>,
    output: &mut dyn FnMut(Vec<u8>),
) -> RepositoryResult<Option<String>> {
    let hook = phase.name().as_str();
    output(format!("hook {hook} started\n").into_bytes());
    let result = run_editor_commit_hook(repo, phase, &mut |_, bytes| output(bytes))
        .context(RepositoryError::Operation(hook))?;
    let code = result.status().unwrap_or(0);
    output(format!("hook {hook} finished ({code})\n").into_bytes());
    let HookResult::Failed { output, .. } = result else {
        return Ok(None);
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let text = match (stdout.is_empty(), stderr.is_empty()) {
        (_, true) => stdout.into_owned(),
        (true, false) => stderr.into_owned(),
        (false, false) => format!("{stdout}\n{stderr}"),
    };
    Ok(Some(text))
}

fn prettify(repo: &Repository, message: &str) -> RepositoryResult<String> {
    if message.contains('\0') {
        return Err(Report::new(RepositoryError::Operation(
            "invalid commit message",
        )));
    }
    let comment = repo
        .config()
        .snapshot()
        .context(RepositoryError::Operation("reading commit configuration"))?
        .get("core.commentChar")
        .ok()
        .flatten()
        .and_then(|value| value.chars().next())
        .map_or(b'#', |value| u32::from(value).to_le_bytes()[0]);
    let mut result = String::new();
    let mut blank = false;
    for line in message.split('\n') {
        if line.as_bytes().first() == Some(&comment) {
            continue;
        }
        let line = line.trim_end_matches(|c: char| c.is_ascii_whitespace() || c == '\u{b}');
        if line.is_empty() {
            blank = true;
            continue;
        }
        if blank && !result.is_empty() {
            result.push('\n');
        }
        result.push_str(line);
        result.push('\n');
        blank = false;
    }
    Ok(result)
}
