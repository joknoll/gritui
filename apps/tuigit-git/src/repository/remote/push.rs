use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use crossbeam_channel::Sender;
use grit_lib::{
    command_runner::hooks::HookStdio,
    config::{ConfigFile, ConfigScope, ConfigSet, environment::RepositoryOptions},
    error::{Error, Result},
    objects::ObjectId,
    progress::{CancelToken, ProgressPhase, ProgressSink},
    refs::store::{Expected, RawRef, RefName, RefTransaction, RefUpdate, RefUpdateFlags},
    remote::{
        HttpClientFactory, Remote, RemoteError, RemoteUrl,
        http_client::HttpClient,
        protocol::{ProtocolPolicyInputs, check_protocol_allowed_with},
        push_report::{PushRefResult, PushRefStatus},
        transfer::{PushOptions, PushRefSpec},
    },
    repo::{Repository, local_config_write_path},
    state::HeadState,
};

use super::http::ReadOnlyHttp;
use crate::repository::{Completion, discovery::discover_with_options};

type PrepareResult<T> = std::result::Result<T, PushBlocked>;

pub(crate) struct PushPreview {
    pub(crate) token: u64,
    pub(crate) remote: String,
    pub(crate) destination: String,
    pub(crate) short_oid: String,
}

#[derive(Clone, Copy)]
pub(crate) enum PushBlocked {
    Repository,
    Detached,
    Unborn,
    Head,
    Revert,
    Route,
    Protocol,
    TransportScheme,
    Expired,
    Changed,
    Hook,
    Auth,
    Transport,
}

impl PushBlocked {
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::Repository => "Could not open the repository for push",
            Self::Detached => "Attach HEAD to a branch before pushing",
            Self::Unborn => "Commit to the current branch before pushing",
            Self::Head => "Could not read the current branch and its commit",
            Self::Revert => "Finish or abort the active revert before pushing",
            Self::Route => {
                "Push needs one supported named remote and one non-force branch destination"
            }
            Self::Protocol => "Push transport is not allowed by repository policy",
            Self::TransportScheme => "Push supports local repositories, SSH, and HTTPS",
            Self::Expired => "Push approval expired; prepare it again",
            Self::Changed => "Push source or configuration changed; prepare it again",
            Self::Hook => "Pre-push hook failed; no updates were sent",
            Self::Auth => "Could not authenticate to the push remote; no updates were sent",
            Self::Transport => "Could not complete push before sending updates",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Publication {
    Updated,
    UpToDate,
}

#[derive(Clone, Copy)]
pub(crate) enum TrackingFailure {
    Ref,
    Upstream,
}

pub(crate) enum PushResult {
    Confirmed(Publication),
    TrackingIncomplete(Publication, TrackingFailure),
    Rejected(PushRefStatus),
    Blocked(PushBlocked),
    SendUnconfirmed,
}

impl PushResult {
    pub(crate) fn message(&self) -> &'static str {
        match self {
            Self::Confirmed(Publication::Updated) => "Push confirmed: remote branch updated",
            Self::Confirmed(Publication::UpToDate) => {
                "Push confirmed: remote branch already up to date"
            }
            Self::TrackingIncomplete(Publication::Updated, TrackingFailure::Ref) => {
                "Remote branch updated, but local tracking ref was not updated"
            }
            Self::TrackingIncomplete(Publication::Updated, TrackingFailure::Upstream) => {
                "Remote branch updated, but local upstream setup did not complete"
            }
            Self::TrackingIncomplete(Publication::UpToDate, TrackingFailure::Ref) => {
                "Remote branch already up to date, but local tracking ref was not updated"
            }
            Self::TrackingIncomplete(Publication::UpToDate, TrackingFailure::Upstream) => {
                "Remote branch already up to date, but local upstream setup did not complete"
            }
            Self::Rejected(
                PushRefStatus::RejectNonFastForward | PushRefStatus::RejectFetchFirst,
            ) => "Push rejected: remote branch cannot be fast-forwarded from the approved tip",
            Self::Rejected(_) => "Push rejected: the requested remote update was refused",
            Self::Blocked(reason) => reason.message(),
            Self::SendUnconfirmed => "Push outcome unknown; check the remote before trying again",
        }
    }
}

#[derive(Default)]
pub(in crate::repository) struct PushWorker {
    next_token: u64,
    pending: Option<(u64, Arc<PushPlan>)>,
}

impl PushWorker {
    pub(in crate::repository) fn prepare(
        &mut self,
        path: &Path,
        revert_active: bool,
    ) -> PrepareResult<PushPreview> {
        self.pending = None;
        if revert_active {
            return Err(PushBlocked::Revert);
        }
        let plan = Arc::new(PushPlan::read(&open(path)?)?);
        let token = self.next_token.checked_add(1).ok_or(PushBlocked::Expired)?;
        self.next_token = token;
        let preview = PushPreview {
            token,
            remote: plan.name.clone(),
            destination: plan.destination.clone(),
            short_oid: plan.oid.to_hex()[..12].to_owned(),
        };
        self.pending = Some((token, plan));
        Ok(preview)
    }

    pub(in crate::repository) fn discard(&mut self, token: u64) {
        self.pending.take_if(|(pending, _)| *pending == token);
    }

    pub(in crate::repository) fn apply(
        &mut self,
        path: &Path,
        token: u64,
        revert_active: bool,
        output: &Sender<Completion>,
    ) -> PushResult {
        let Some((_, plan)) = self.pending.take_if(|(pending, _)| *pending == token) else {
            return PushResult::Blocked(PushBlocked::Expired);
        };
        if revert_active {
            return PushResult::Blocked(PushBlocked::Revert);
        }
        let Ok(repo) = open(path) else {
            return PushResult::Blocked(PushBlocked::Changed);
        };
        if !plan.matches(&repo) {
            return PushResult::Blocked(PushBlocked::Changed);
        }
        let approved = Arc::clone(&plan);
        let source = path.to_owned();
        let opts = PushOptions::default()
            .with_approval_check(Arc::clone(&plan.config), move || {
                open(&source).is_ok_and(|repo| approved.matches(&repo))
            });
        let spec = PushRefSpec::default()
            .with_src(Some(plan.oid))
            .with_src_ref(Some(plan.branch_ref.clone()))
            .with_dst(plan.destination.clone());

        let mut progress = PushProgress(output);
        progress.line("Checking receive-pack and pre-push policy\n");
        let result = repo.remotes().push(
            &plan.remote,
            &[spec],
            opts,
            &mut progress,
            &CancelToken::never(),
            Some(&PushHttp(ReadOnlyHttp(repo.environment()))),
        );
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(Error::Remote(RemoteError::PushSendUnconfirmed)) => {
                return PushResult::SendUnconfirmed;
            }
            Err(Error::Remote(RemoteError::PushApprovalChanged)) => {
                return PushResult::Blocked(PushBlocked::Changed);
            }
            Err(Error::Remote(RemoteError::PushGuardUnavailable)) => {
                return PushResult::Blocked(PushBlocked::Route);
            }
            Err(Error::Hook(_)) => return PushResult::Blocked(PushBlocked::Hook),
            Err(Error::Remote(
                RemoteError::Auth { .. }
                | RemoteError::Credential { .. }
                | RemoteError::CredentialsUnavailable { .. },
            )) => return PushResult::Blocked(PushBlocked::Auth),
            Err(_) => return PushResult::Blocked(PushBlocked::Transport),
        };
        let [result] = outcome.results.as_slice() else {
            return PushResult::SendUnconfirmed;
        };
        if result.remote_ref != plan.destination || result.deletion || result.forced {
            return PushResult::SendUnconfirmed;
        }
        if outcome.has_rejections() {
            return PushResult::Rejected(result.status.clone());
        }
        if result.new_oid != Some(plan.oid) {
            return PushResult::SendUnconfirmed;
        }
        let publication = match result.status {
            PushRefStatus::Ok => Publication::Updated,
            PushRefStatus::UpToDate => Publication::UpToDate,
            _ => return PushResult::SendUnconfirmed,
        };
        match plan.finish_tracking(path, result) {
            Ok(()) => PushResult::Confirmed(publication),
            Err(failure) => PushResult::TrackingIncomplete(publication, failure),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Upstream {
    Keep,
    SetMerge,
    SetBoth,
}

struct TrackingRef {
    name: RefName,
    tip: Option<ObjectId>,
}

struct PushPlan {
    git_dir: PathBuf,
    branch_ref: String,
    branch: String,
    oid: ObjectId,
    name: String,
    destination: String,
    remote: Remote,
    local_destination: Option<PathBuf>,
    tracking: Option<TrackingRef>,
    upstream: Upstream,
    config: Arc<ConfigSet>,
}

impl PushPlan {
    fn read(repo: &Repository) -> PrepareResult<Self> {
        let (branch_ref, branch, oid) =
            match repo.references().head().map_err(|_| PushBlocked::Head)? {
                HeadState::Branch {
                    refname,
                    short_name,
                    oid: Some(oid),
                } => (refname, short_name, oid),
                HeadState::Branch { oid: None, .. } => return Err(PushBlocked::Unborn),
                HeadState::Detached { .. } => return Err(PushBlocked::Detached),
                HeadState::Invalid => return Err(PushBlocked::Head),
            };
        let source = RefName::new(&branch_ref).map_err(|_| PushBlocked::Head)?;
        if branch_ref.strip_prefix("refs/heads/") != Some(branch.as_str())
            || repo
                .references()
                .store()
                .read_raw(source.as_ref())
                .map_err(|_| PushBlocked::Head)?
                != Some(RawRef::Direct(oid))
            || repo.odb().commit_tree(&oid).is_err()
        {
            return Err(PushBlocked::Head);
        }

        let config = repo.config().snapshot().map_err(|_| PushBlocked::Route)?;
        let remotes = repo.remotes().list().map_err(|_| PushBlocked::Route)?;
        let branch_remote = setting(&config, &format!("branch.{branch}.remote"))?;
        let push_remote = setting(&config, &format!("branch.{branch}.pushremote"))?;
        let push_default_remote = setting(&config, "remote.pushdefault")?;
        let name = branch_remote
            .clone()
            .or(push_remote)
            .or(push_default_remote)
            .or_else(|| {
                if remotes.iter().any(|name| name == "origin") {
                    Some("origin".into())
                } else if let [only] = remotes.as_slice() {
                    Some(only.clone())
                } else {
                    None
                }
            })
            .ok_or(PushBlocked::Route)?;
        if name.starts_with('.')
            || name.contains('/')
            || !remotes.contains(&name)
            || RefName::new(&format!("refs/remotes/{name}/push")).is_err()
        {
            return Err(PushBlocked::Route);
        }
        if !config
            .get_all_raw(&format!("remote.{name}.push"))
            .is_empty()
            || !config
                .get_all_raw(&format!("remote.{name}.receivepack"))
                .is_empty()
            || !config
                .get_all_raw(&format!("remote.{name}.proxy"))
                .is_empty()
            || !config
                .get_all_raw(&format!("remote.{name}.proxyauthmethod"))
                .is_empty()
            || !config.get_all_raw("push.pushoption").is_empty()
            || config
                .get_bool("push.followtags")
                .map_err(|_| PushBlocked::Route)?
                .unwrap_or(false)
            || config
                .get_bool(&format!("remote.{name}.mirror"))
                .map_err(|_| PushBlocked::Route)?
                .unwrap_or(false)
        {
            return Err(PushBlocked::Route);
        }
        let merge_key = format!("branch.{branch}.merge");
        let merge = match config.get_all_raw(&merge_key).as_slice() {
            [] => None,
            [Some(value)] if value.starts_with("refs/heads/") && RefName::new(value).is_ok() => {
                Some(value.clone())
            }
            _ => return Err(PushBlocked::Route),
        };
        let upstream = match (&branch_remote, &merge) {
            (Some(_), Some(_)) => Upstream::Keep,
            (Some(_), None) => Upstream::SetMerge,
            (None, None) => Upstream::SetBoth,
            (None, Some(_)) => return Err(PushBlocked::Route),
        };
        let destination = match setting(&config, "push.default")?
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            None | Some("simple" | "current") => branch_ref.clone(),
            Some("upstream" | "tracking") => merge.unwrap_or_else(|| branch_ref.clone()),
            _ => return Err(PushBlocked::Route),
        };
        let mut remote =
            Remote::from_config_for_single_push(&config, &name).map_err(|_| PushBlocked::Route)?;
        check_protocol(repo, &config, remote.push_url())?;
        let local_destination = remote
            .pin_local_push_directory(repo)
            .map_err(|_| PushBlocked::Route)?;
        let tracking = repo
            .remotes()
            .push_tracking_ref(&name, &destination)
            .map_err(|_| PushBlocked::Route)?
            .map(|name_ref| {
                // Do not update local branches, another remote's namespace or a symbolic alias.
                let branch = name_ref
                    .strip_prefix(&format!("refs/remotes/{name}/"))
                    .ok_or(PushBlocked::Route)?;
                if branch == "HEAD" {
                    return Err(PushBlocked::Route);
                }
                let tracking = RefName::new(&name_ref).map_err(|_| PushBlocked::Route)?;
                let tip = match repo
                    .references()
                    .store()
                    .read_raw(tracking.as_ref())
                    .map_err(|_| PushBlocked::Route)?
                {
                    Some(RawRef::Direct(oid)) => Some(oid),
                    None => None,
                    _ => return Err(PushBlocked::Route),
                };
                Ok(TrackingRef {
                    name: tracking,
                    tip,
                })
            })
            .transpose()?;
        if upstream != Upstream::Keep && tracking.is_none() {
            return Err(PushBlocked::Route);
        }
        Ok(Self {
            git_dir: repo.git_dir().to_owned(),
            branch_ref,
            branch,
            oid,
            name,
            destination,
            remote,
            local_destination,
            tracking,
            upstream,
            config,
        })
    }

    fn matches(&self, repo: &Repository) -> bool {
        Self::read(repo).is_ok_and(|now| {
            self.git_dir == now.git_dir
                && self.branch_ref == now.branch_ref
                && self.oid == now.oid
                && self.name == now.name
                && self.destination == now.destination
                && self.remote.push_url() == now.remote.push_url()
                && self.local_destination == now.local_destination
                && self.tracking.as_ref().map(|tracking| &tracking.name)
                    == now.tracking.as_ref().map(|tracking| &tracking.name)
                && self.upstream == now.upstream
                // Also bind hook selection, transport settings, and upstream/refspec precedence.
                && self.config.entries().iter().map(|e| (&e.key, &e.value, e.scope, &e.file))
                    .eq(now.config.entries().iter().map(|e| (&e.key, &e.value, e.scope, &e.file)))
        })
    }

    fn finish_tracking(
        &self,
        path: &Path,
        result: &PushRefResult,
    ) -> std::result::Result<(), TrackingFailure> {
        if let Some(tracking) = &self.tracking {
            let repo = open(path).map_err(|_| TrackingFailure::Ref)?;
            if !self.matches(&repo) {
                return Err(TrackingFailure::Ref);
            }
            update_tracking_ref(&repo, tracking, result).map_err(|_| TrackingFailure::Ref)?;
        }
        if self.upstream != Upstream::Keep {
            let config_path = local_config_write_path(&self.git_dir);
            if std::fs::symlink_metadata(&config_path).is_ok_and(|m| m.is_symlink()) {
                return Err(TrackingFailure::Upstream);
            }
            ConfigFile::edit_locked(&config_path, ConfigScope::Local, |config| {
                if !open(path).is_ok_and(|repo| {
                    self.matches(&repo) && local_config_write_path(repo.git_dir()) == config_path
                }) {
                    return Err(RemoteError::PushApprovalChanged.into());
                }
                if self.upstream == Upstream::SetBoth {
                    config.set(&format!("branch.{}.remote", self.branch), &self.name)?;
                }
                config.set(&format!("branch.{}.merge", self.branch), &self.destination)?;
                Ok(())
            })
            .map_err(|_| TrackingFailure::Upstream)?;
        }
        Ok(())
    }
}

fn open(path: &Path) -> PrepareResult<Repository> {
    let opts = RepositoryOptions::from_process().with_hook_stdio(HookStdio::Capture);
    discover_with_options(path, &opts).map_err(|_| PushBlocked::Repository)
}

fn setting(config: &ConfigSet, key: &str) -> PrepareResult<Option<String>> {
    config.get(key).map_err(|_| PushBlocked::Route)
}

fn check_protocol(repo: &Repository, config: &ConfigSet, url: &RemoteUrl) -> PrepareResult<()> {
    let protocol = match url {
        RemoteUrl::Local(_) | RemoteUrl::File(_) => "file",
        RemoteUrl::Ssh(_) => "ssh",
        RemoteUrl::Https(_) => "https",
        _ => return Err(PushBlocked::TransportScheme),
    };
    let env = repo.environment();
    let policy = ProtocolPolicyInputs::default()
        .with_git_allow_protocol(env.var("GIT_ALLOW_PROTOCOL"))
        .with_git_protocol_from_user(env.var("GIT_PROTOCOL_FROM_USER"))
        .with_specific_allow(setting(config, &format!("protocol.{protocol}.allow"))?)
        .with_blanket_allow(setting(config, "protocol.allow")?);
    check_protocol_allowed_with(protocol, &policy).map_err(|_| PushBlocked::Protocol)
}

fn update_tracking_ref(
    repo: &Repository,
    tracking: &TrackingRef,
    result: &PushRefResult,
) -> Result<()> {
    let oid = result.new_oid.ok_or(RemoteError::PushApprovalChanged)?;
    let store = repo.references().store();
    let expected = match store.read_raw(tracking.name.as_ref())? {
        Some(RawRef::Direct(now)) if now == oid => return Ok(()),
        // Preserve a tracking ref changed by another operation since approval.
        Some(RawRef::Direct(now)) if Some(now) == tracking.tip => Expected::Oid(now),
        None if tracking.tip.is_none() => Expected::Missing,
        _ => return Err(RemoteError::PushApprovalChanged.into()),
    };
    let update = RefUpdate::new(tracking.name.clone(), Some(RawRef::Direct(oid)))
        .with_expected(expected)
        .with_flags(RefUpdateFlags::default().with_no_deref(true));
    let transaction = RefTransaction::new().update(update)?;
    store.prepare(transaction)?.commit()?;
    Ok(())
}

struct PushProgress<'a>(&'a Sender<Completion>);

impl PushProgress<'_> {
    fn line(&mut self, line: &'static str) {
        // Progress should not block the worker if the UI is backlogged.
        let _ = self
            .0
            .try_send(Completion::OperationOutput(line.as_bytes().to_vec()));
    }
}

impl ProgressSink for PushProgress<'_> {
    fn start(&mut self, phase: ProgressPhase, _total: Option<u64>) {
        if phase == ProgressPhase::SendingObjects {
            self.line("Sending approved objects\n");
        }
    }
}

struct PushHttp<'a>(ReadOnlyHttp<'a>);

impl HttpClientFactory for PushHttp<'_> {
    fn create(&self, config: &ConfigSet) -> Result<Box<dyn HttpClient>> {
        Ok(Box::new(self.0.client(config)?.with_fixed_push_route()))
    }

    fn create_for_preflight(&self, config: &ConfigSet) -> Result<Box<dyn HttpClient>> {
        self.create(config)
    }
}
