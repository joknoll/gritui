//! Named fetch-all orchestration for embedders that require scoped ref publication.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use crate::config::ConfigSet;
use crate::error::{Error, RefError};
use crate::fetch::fetch_remote_into_guarded;
use crate::lockfile::{LockError, LockFile, LockWait};
use crate::progress::{CancelToken, HttpWaitGuard, ProgressSink};
use crate::protocol::{check_protocol_allowed_with, ProtocolPolicyInputs};
use crate::refs::store::RefStoreError;
use crate::remote::{HttpClientFactory, RemoteError, RemoteUrl};
use crate::repo::Repository;
use crate::transfer::named_fetch::{validate_config, NamedFetchRefError, NamedFetchScope};
use crate::transfer::{FetchOptions, FetchOutcome, GuardedNamedFetchRefKind, TagMode};
use crate::transport::{http::SmartHttpTransport, ConnectOptions, SshTransport};
use crate::transport_path::resolve_local_remote_git_dir;

use super::{configured_remote_names_in_config_order, RepositoryRemotes};

/// Fetch-all refusal or failure. Safe to present without exposing remote URLs,
/// remote output, configuration contents or helper diagnostics.
#[derive(Debug, thiserror::Error)]
#[error("{detail}{effects}")]
pub struct GuardedFetchError {
    detail: String,
    effects: Effects,
}

#[derive(Debug, Default)]
struct Effects {
    prior_updates: usize,
    uncertain_refs: bool,
}

impl std::fmt::Display for Effects {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.prior_updates != 0 {
            write!(f, "; {} ref updates already applied", self.prior_updates)?;
        }
        if self.uncertain_refs {
            f.write_str("; refs or reflogs may have changed, inspect before retrying")?;
        }
        Ok(())
    }
}

impl GuardedFetchError {
    fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            effects: Effects::default(),
        }
    }

    fn remote(slot: usize, failure: &Error, prior_updates: usize) -> Self {
        let named = match failure {
            Error::Ref(RefError::Store(RefStoreError::Backend(payload))) => {
                payload.downcast_ref::<NamedFetchRefError>()
            }
            _ => None,
        };
        let reason = match named {
            Some(NamedFetchRefError::Commit { .. }) => "could not publish all refs".to_owned(),
            Some(error) => error.to_string(),
            None => match failure {
                Error::Cancelled => "fetch cancelled",
                Error::Remote(
                    RemoteError::Auth { .. } | RemoteError::CredentialsUnavailable { .. },
                ) => "authentication failed",
                _ => "transfer did not complete successfully",
            }
            .to_owned(),
        };
        Self {
            detail: format!("configured remote #{slot}: {reason}; FETCH_HEAD left alone"),
            effects: Effects {
                prior_updates,
                uncertain_refs: matches!(named, Some(NamedFetchRefError::Commit { .. })),
            },
        }
    }

    fn fetch_head(detail: &'static str, prior_updates: usize) -> Self {
        Self {
            detail: detail.into(),
            effects: Effects {
                prior_updates,
                uncertain_refs: false,
            },
        }
    }
}

struct PlannedRemote {
    name: String,
    endpoint: Endpoint,
    options: FetchOptions,
}

enum Endpoint {
    Local(PathBuf),
    Ssh(String),
    Https(String),
}

impl RepositoryRemotes<'_> {
    // TODO(grit): Drop when named fetch can bind an authoritative listing to raw
    // tracking-ref expectations, verify service completion and publish one worktree
    // FETCH_HEAD after all enabled remotes complete.
    /// Fetch configured remotes using one scoped branch mapping per remote, all tags,
    /// and pruning only direct refs in each exclusive tracking namespace. Skips remotes
    /// with `skipFetchAll`. HTTP clients must refuse redirects and avoid credential writes.
    /// Returns the number of updated refs. No enabled remotes is a no-op.
    ///
    /// # Errors
    ///
    /// Refuses unsupported options, namespaces, mappings and transports. Stops at the
    /// first failure. Refs or objects from earlier work are not rolled back; the old
    /// worktree `FETCH_HEAD` is left alone unless every enabled fetch completes.
    pub fn fetch_guarded_named_all(
        &self,
        progress: &mut dyn ProgressSink,
        cancel: &CancelToken,
        http_factory: &dyn HttpClientFactory,
    ) -> Result<usize, GuardedFetchError> {
        let repo = self.repo;
        let config = repo
            .config()
            .snapshot()
            .map_err(|_| GuardedFetchError::new("cannot read fetch configuration"))?;
        let mut remotes = Vec::new();
        for name in configured_remote_names_in_config_order(&config) {
            if config
                .get_bool(&format!("remote.{name}.skipFetchAll"))
                .map_err(|_| GuardedFetchError::new("invalid skipFetchAll setting"))?
                .unwrap_or(false)
            {
                continue;
            }
            let slot = remotes.len() + 1;
            remotes.push(plan_remote(repo, &config, name).map_err(|reason| {
                GuardedFetchError::new(format!("configured remote #{slot}: {reason}"))
            })?);
        }
        if remotes.is_empty() {
            return Ok(0);
        }
        let head = repo
            .references()
            .head()
            .map_err(|_| GuardedFetchError::new("cannot read checkout HEAD"))?;
        let merge = head.branch_name().map(|branch| {
            (
                config.value(&format!("branch.{branch}.remote")),
                config.values_all(&format!("branch.{branch}.merge")),
            )
        });
        let fetch_head = repo.git_dir().join("FETCH_HEAD");
        let lock_path = repo.git_dir().join("FETCH_HEAD.lock");
        let mut lock = LockFile::acquire(&lock_path, LockWait::Immediately).map_err(|error| {
            GuardedFetchError::new(match error {
                LockError::Held { .. } => "FETCH_HEAD is locked",
                _ => "cannot lock FETCH_HEAD",
            })
        })?;
        match std::fs::symlink_metadata(&fetch_head) {
            Ok(entry) if entry.is_file() => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err(GuardedFetchError::new("FETCH_HEAD is not a regular file")),
        }
        let mut merge_rows = String::new();
        let mut other_rows = String::new();
        let mut prior_updates = 0;
        for (i, remote) in remotes.into_iter().enumerate() {
            let slot = i + 1;
            let outcome = fetch_one(
                repo,
                &config,
                remote.endpoint,
                remote.options,
                progress,
                cancel,
                http_factory,
            )
            .map_err(|error| GuardedFetchError::remote(slot, &error, prior_updates))?;
            prior_updates += outcome.changed_ref_count();
            for row in outcome.guarded_named_fetch_rows() {
                let branch = row.kind == GuardedNamedFetchRefKind::Branch;
                let for_merge = branch
                    && merge.as_ref().is_some_and(|(name, refs)| {
                        name.as_deref() == Some(&remote.name)
                            && refs.iter().any(|r| r == row.source)
                    });
                let (buffer, flag) = if for_merge {
                    (&mut merge_rows, "")
                } else {
                    (&mut other_rows, "not-for-merge")
                };
                use std::fmt::Write as _;
                let (kind, short) = if branch {
                    ("branch", &row.source["refs/heads/".len()..])
                } else {
                    ("tag", &row.source["refs/tags/".len()..])
                };
                // The ref name is validated and Rust quoting escapes literal quotes.
                let _ = writeln!(
                    buffer,
                    "{}\t{flag}\t{kind} {short:?} of configured remote #{slot}",
                    row.oid.to_hex()
                );
            }
        }
        validate_config(repo, &config).map_err(|_| {
            GuardedFetchError::fetch_head(
                "configuration changed during fetch; FETCH_HEAD left alone",
                prior_updates,
            )
        })?;
        lock.write_all(merge_rows.as_bytes())
            .and_then(|()| lock.write_all(other_rows.as_bytes()))
            .map_err(|_| {
                GuardedFetchError::fetch_head("could not stage FETCH_HEAD", prior_updates)
            })?;
        crate::progress::poll_cancel(progress, cancel).map_err(|_| {
            GuardedFetchError::fetch_head("fetch cancelled; FETCH_HEAD left alone", prior_updates)
        })?;
        lock.commit_to(&fetch_head).map_err(|_| {
            GuardedFetchError::fetch_head("could not publish FETCH_HEAD", prior_updates)
        })?;
        Ok(prior_updates)
    }
}

fn plan_remote(
    repo: &Repository,
    config: &Arc<ConfigSet>,
    name: String,
) -> Result<PlannedRemote, String> {
    let scope =
        NamedFetchScope::new(Arc::clone(config), &name).map_err(|error| error.to_string())?;
    let url = config
        .value(&format!("remote.{name}.url"))
        .ok_or("fetch URL is missing")?;
    let url = crate::url_rewrite::rewrite_fetch_url(config, &url);
    let url = RemoteUrl::try_from(url.as_str()).map_err(|_| "unsupported fetch URL")?;
    let (endpoint, protocol) = match url {
        RemoteUrl::Local(_) | RemoteUrl::File(_) => {
            let path = resolve_local_remote_git_dir(
                &url.to_url_string(),
                repo.git_dir(),
                repo.work_tree(),
            );
            crate::transfer::ensure_local_remote_repository(&path)
                .map_err(|_| "local source repository is unreadable")?;
            let path =
                std::fs::canonicalize(path).map_err(|_| "local source repository is unreadable")?;
            (Endpoint::Local(path), "file")
        }
        RemoteUrl::Ssh(url) if cfg!(unix) => (Endpoint::Ssh(url), "ssh"),
        RemoteUrl::Https(url) => (Endpoint::Https(url), "https"),
        _ => return Err("unsupported fetch transport".into()),
    };
    if protocol != "file"
        && crate::protocol::try_effective_client_protocol_version_from_config(config)
            .map_err(|_| "invalid fetch protocol version")?
            != 2
    {
        return Err("guarded wire fetch requires protocol v2".into());
    }
    let env = repo.environment();
    let policy = ProtocolPolicyInputs::default()
        .with_git_allow_protocol(env.var("GIT_ALLOW_PROTOCOL"))
        .with_git_protocol_from_user(env.var("GIT_PROTOCOL_FROM_USER"))
        .with_specific_allow(config.value(&format!("protocol.{protocol}.allow")))
        .with_blanket_allow(config.value("protocol.allow"));
    check_protocol_allowed_with(protocol, &policy)
        .map_err(|_| "fetch transport is denied by policy")?;
    let mut options = FetchOptions::new();
    options.remote_name = Some(name.clone());
    options.refspecs = vec![scope.mapping().to_owned()];
    options.tags = TagMode::All;
    options.prune = true;
    options.environment = env.clone();
    options.thread_policy = repo.thread_policy();
    scope
        .validate(repo, &options)
        .map_err(|error| error.to_string())?;
    options.named_scope = Some(scope);
    Ok(PlannedRemote {
        name,
        endpoint,
        options,
    })
}

fn fetch_one(
    repo: &Repository,
    config: &Arc<ConfigSet>,
    endpoint: Endpoint,
    mut opts: FetchOptions,
    progress: &mut dyn ProgressSink,
    cancel: &CancelToken,
    http_factory: &dyn HttpClientFactory,
) -> crate::error::Result<FetchOutcome> {
    crate::progress::poll_cancel(progress, cancel)?;
    validate_config(repo, config)?;
    let (stack_watch, _wait_guard) = HttpWaitGuard::bind(cancel);
    let mut connect = ConnectOptions {
        protocol_version: 2,
        cancel: Some(crate::progress::connect_cancel_arc(
            cancel,
            Arc::clone(&stack_watch),
        )),
        stack_watch,
        ..Default::default()
    };
    connect.bind_stack_cancel(cancel);
    let mut conn = match endpoint {
        Endpoint::Local(path) => {
            return crate::transfer::fetch_local_into(repo, &path, &opts, progress, cancel)
        }
        Endpoint::Ssh(url) => SshTransport::new()
            .with_command_runner(repo.command_runner())
            .with_ssh_environment(Arc::new(repo.environment().clone()))
            .with_ssh_config(Arc::clone(config))
            .with_batch_mode(true)
            .connect_for_guarded_fetch(&url, &connect, cancel)?,
        Endpoint::Https(url) => {
            let client = http_factory.create(config)?;
            client.set_operation_cancel(connect.cancel.clone());
            let client: Arc<dyn crate::transport::http::HttpClient> = Arc::from(client);
            SmartHttpTransport::new(client)
                .connect_for_guarded_fetch_with_owner(&url, &connect, cancel)?
        }
    };
    fetch_remote_into_guarded(repo, &mut *conn, &mut opts, progress, cancel)
}
