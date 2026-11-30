//! Reflog entries for branch checkout and branch creation (Git-compatible messages).

use crate::config::ConfigSet;
use crate::diff::zero_oid;
use crate::error::Result;
use crate::ident_resolve::resolve_loose_committer_identity_with;
use crate::objects::ObjectId;
use crate::refs::handle::ExistingRef;
use crate::refs::store::{
    Expected, PreparedRefTransaction, RawRef, RefName, RefNameRef, RefStoreError, RefTransaction,
    RefUpdate, RefUpdateFlags, ReflogUpdate,
};
use crate::refs::{
    append_reflog_on_store, commit_ref_update_on_store, create_ref_with_reflog_on_store,
    delete_ref_on_store, update_direct_ref_on_store, write_symbolic_ref_on_store,
};
use crate::repo::Repository;
use crate::state::{resolve_head_for_repository, HeadState};

/// Committer identity line for reflog updates (`Name <email> epoch tz`).
pub(crate) fn checkout_reflog_identity(repo: &Repository) -> String {
    let env = repo.environment();
    let config = ConfigSet::load(
        env,
        Some(repo.git_dir()),
        &crate::config::LoadConfigOptions::standard(env, Some(repo.git_dir())),
    )
    .unwrap_or_default();
    resolve_loose_committer_identity_with(env, &config, repo.identity_now())
}

/// `from` side of `checkout: moving from … to …` for the current `HEAD` state.
#[must_use]
pub(crate) fn checkout_reflog_from_label(head: &HeadState) -> Option<String> {
    match head {
        HeadState::Branch { short_name, .. } => Some(short_name.clone()),
        HeadState::Detached { oid } => Some(oid.to_hex()),
        HeadState::Invalid => None,
    }
}

/// Source label for `branch: Created from …` after `grit branch` (implicit start at `HEAD`).
#[must_use]
pub(crate) fn branch_create_reflog_source_label(head: &HeadState) -> String {
    match head {
        HeadState::Branch {
            short_name,
            oid: Some(_),
            ..
        } => short_name.clone(),
        HeadState::Detached { .. } => "HEAD".to_owned(),
        HeadState::Branch { .. } | HeadState::Invalid => "HEAD".to_owned(),
    }
}

/// Source label for `branch: Created from …` when `grit switch -c` supplies an explicit start point.
#[must_use]
pub(crate) fn switch_create_reflog_source_label(start_point: Option<&str>) -> String {
    match start_point {
        None => "HEAD".to_owned(),
        Some(spec) => spec.to_owned(),
    }
}

/// Append `checkout: moving from … to …` on `HEAD`.
///
/// Respects `core.logAllRefUpdates` for auto-creating a new log, but still appends when
/// `HEAD` already has a reflog (Git `append_reflog` semantics).
pub(crate) fn append_head_checkout_reflog(
    repo: &Repository,
    old_oid: ObjectId,
    new_oid: ObjectId,
    from_label: &str,
    to_label: &str,
) -> Result<()> {
    let config = ConfigSet::load(
        repo.environment(),
        Some(repo.git_dir()),
        &crate::config::LoadConfigOptions::standard(repo.environment(), Some(repo.git_dir())),
    )
    .unwrap_or_default();
    let identity = checkout_reflog_identity(repo);
    let message = format!("checkout: moving from {from_label} to {to_label}");
    append_reflog_on_store(
        repo.ref_store(),
        "HEAD",
        &old_oid,
        &new_oid,
        &identity,
        &message,
        false,
        &config,
    )
}

/// Create a branch ref and `branch: Created from …` reflog atomically.
pub(crate) fn create_branch_ref_with_reflog(
    repo: &Repository,
    branch_ref: &str,
    start_oid: ObjectId,
    source_label: &str,
) -> Result<()> {
    let config = repo.config().snapshot()?;
    let identity =
        resolve_loose_committer_identity_with(repo.environment(), &config, repo.identity_now());
    let message = format!("branch: Created from {source_label}");
    create_ref_with_reflog_on_store(
        repo.ref_store(),
        repo.git_dir(),
        &config,
        branch_ref,
        &start_oid,
        &identity,
        &message,
    )
}

/// Move an existing branch ref and append `branch: Reset to …` to its reflog.
pub(crate) fn reset_branch_ref_with_reflog(
    repo: &Repository,
    branch_ref: &str,
    new_oid: ObjectId,
    source_label: &str,
    existing: &ExistingRef,
) -> Result<()> {
    let identity = checkout_reflog_identity(repo);
    let message = format!("branch: Reset to {source_label}");
    let config = ConfigSet::load(
        repo.environment(),
        Some(repo.git_dir()),
        &crate::config::LoadConfigOptions::standard(repo.environment(), Some(repo.git_dir())),
    )
    .unwrap_or_default();
    let reflog =
        if crate::refs::should_autocreate_reflog_with_config(&config, repo.git_dir(), branch_ref)
            || repo
                .ref_store()
                .reflog_exists(RefNameRef::from_trusted(branch_ref))?
        {
            Some(ReflogUpdate {
                identity,
                message,
                time: time::OffsetDateTime::now_utc(),
                old_oid: None,
                new_oid: None,
            })
        } else {
            None
        };
    let (expected, no_deref) = match &existing.raw {
        RawRef::Symbolic(target) => (
            Expected::Symref(RefName::from_trusted(target.clone())),
            true,
        ),
        RawRef::Direct(oid) => (Expected::Oid(*oid), false),
    };
    commit_ref_update_on_store(
        repo.ref_store(),
        RefUpdate {
            name: RefName::from_trusted(branch_ref.to_owned()),
            new_value: Some(RawRef::Direct(new_oid)),
            expected,
            reflog,
            flags: RefUpdateFlags {
                no_deref,
                ..RefUpdateFlags::default()
            },
        },
    )
}

fn write_head(repo: &Repository, value: &RawRef) -> Result<()> {
    match value {
        RawRef::Symbolic(target) => {
            write_symbolic_ref_on_store(repo.ref_store(), repo.git_dir(), "HEAD", target)
        }
        RawRef::Direct(oid) => update_direct_ref_on_store(
            repo.ref_store(),
            repo.git_dir(),
            crate::refs::store::RefNameRef::from_trusted("HEAD"),
            oid,
        ),
    }
}

fn restore_head(repo: &Repository, head_before: &HeadState) -> Result<()> {
    match head_before {
        HeadState::Branch { refname, .. } => write_head(repo, &RawRef::Symbolic(refname.clone())),
        HeadState::Detached { oid } => write_head(repo, &RawRef::Direct(*oid)),
        HeadState::Invalid => Ok(()),
    }
}

/// Reserve HEAD publication and verify the exact direct refs used for the transition.
/// The checkout holds this prepared transaction across the worktree and index writes.
pub(crate) fn prepare_guarded_checkout_head<'repo>(
    repo: &'repo Repository,
    head: &HeadState,
    branch_ref: RefName,
    target_oid: ObjectId,
    branch_label: &str,
) -> Result<Box<dyn PreparedRefTransaction + 'repo>> {
    let (expected, source) = match head {
        HeadState::Branch { refname, oid, .. } => {
            let name = RefName::new(refname)?;
            let source = if name == branch_ref {
                // The destination guard also protects the source, but only if both
                // snapshots observed the same tip.
                if *oid != Some(target_oid) {
                    return Err(RefStoreError::ExpectedMismatch {
                        name: refname.clone(),
                        expected: Expected::Oid(target_oid),
                        actual: oid.map(RawRef::Direct),
                    }
                    .into());
                }
                None
            } else {
                Some(RefUpdate::verify_raw(
                    name.clone(),
                    oid.map_or(Expected::Missing, Expected::Oid),
                ))
            };
            (Expected::Symref(name), source)
        }
        HeadState::Detached { oid } => (Expected::Oid(*oid), None),
        HeadState::Invalid => return Err(crate::error::RefError::InvalidHead.into()),
    };
    let store = repo.ref_store();
    let config = repo.config().snapshot()?;
    let reflog = if crate::refs::reflog_wanted(store, &config, "HEAD")? {
        checkout_reflog_from_label(head).map(|from| ReflogUpdate {
            identity: checkout_reflog_identity(repo),
            message: format!("checkout: moving from {from} to {branch_label}"),
            time: time::OffsetDateTime::UNIX_EPOCH,
            old_oid: Some(head.oid().copied().unwrap_or_else(zero_oid)),
            new_oid: Some(target_oid),
        })
    } else {
        None
    };
    let head_update = RefUpdate::new(
        RefName::from_trusted("HEAD"),
        Some(RawRef::Symbolic(branch_ref.as_str().to_owned())),
    )
    .with_expected(expected)
    .with_reflog(reflog)
    .with_flags(RefUpdateFlags::default().with_no_deref(true));
    let mut txn = RefTransaction::new()
        .update(RefUpdate::verify_raw(branch_ref, Expected::Oid(target_oid)))?
        .update(head_update)?;
    if let Some(source) = source {
        txn.push_update(source)?;
    }
    Ok(store.prepare(txn)?)
}

/// Create branch (if needed), move `HEAD`, append checkout reflog; roll back branch on failure.
#[allow(clippy::too_many_arguments)]
pub(crate) fn finish_switch_ref_updates(
    repo: &Repository,
    head_before: &HeadState,
    branch_create: Option<(String, ObjectId, String)>,
    detached: bool,
    branch_ref: &str,
    target_oid: ObjectId,
    from_label: &str,
    to_label: &str,
) -> Result<()> {
    let created_branch = branch_create.as_ref().map(|(name, _, _)| name.clone());
    if let Some((refname, oid, source)) = branch_create {
        create_branch_ref_with_reflog(repo, &refname, oid, &source)?;
    }

    let head_after = if detached {
        RawRef::Direct(target_oid)
    } else {
        RawRef::Symbolic(branch_ref.to_owned())
    };
    if let Err(err) = write_head(repo, &head_after) {
        if let Some(refname) = created_branch {
            let _ = delete_ref_on_store(repo.ref_store(), &refname);
        }
        return Err(err);
    }

    let old_oid = match head_before {
        HeadState::Branch { oid: None, .. } => zero_oid(),
        _ => head_before.oid().copied().unwrap_or_else(zero_oid),
    };

    if let Err(err) = append_head_checkout_reflog(repo, old_oid, target_oid, from_label, to_label) {
        let _ = restore_head(repo, head_before);
        if let Some(refname) = created_branch {
            let _ = delete_ref_on_store(repo.ref_store(), &refname);
        }
        return Err(err);
    }
    Ok(())
}

/// Whether `HEAD` already points at this attached branch tip (no checkout reflog).
pub(crate) fn is_already_on_branch(
    repo: &Repository,
    branch_ref: &str,
    target_oid: ObjectId,
) -> Result<bool> {
    let head = resolve_head_for_repository(repo)?;
    Ok(matches!(
        head,
        HeadState::Branch {
            ref refname,
            oid: Some(oid),
            ..
        } if refname == branch_ref && oid == target_oid
    ))
}

/// Whether detached `HEAD` already points at `target_oid`.
pub(crate) fn is_already_detached_at(repo: &Repository, target_oid: ObjectId) -> Result<bool> {
    let head = resolve_head_for_repository(repo)?;
    Ok(matches!(
        head,
        HeadState::Detached { oid } if oid == target_oid
    ))
}
