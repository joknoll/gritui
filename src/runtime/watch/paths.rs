use crate::repository::{SessionTarget, visit_worktree_paths};
use notify::{ErrorKind, RecommendedWatcher, RecursiveMode, Watcher};
use rootcause::{Report, prelude::ResultExt};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use super::events::EventSink;

#[derive(Clone, Hash, PartialEq, Eq)]
pub(super) struct WatchSpec {
    pub(super) path: PathBuf,
    pub(super) mode: RecursiveMode,
}

pub(super) fn update_watches(
    watcher: &mut RecommendedWatcher,
    target: &SessionTarget,
    installed: &mut HashSet<WatchSpec>,
    sink: &mut EventSink,
) {
    let desired = desired_watches(target, sink);
    if let Err(error) = replace_watches(watcher, installed, desired) {
        sink.report(error);
    }
}

fn desired_watches(target: &SessionTarget, sink: &mut EventSink) -> HashSet<WatchSpec> {
    let mut watches = HashSet::from([WatchSpec {
        path: target.worktree().to_path_buf(),
        mode: RecursiveMode::NonRecursive,
    }]);
    watches.extend(metadata_watches(target.git_dir(), target.common_git_dir()));
    if let Err(error) = add_worktree_watches(target, &mut watches) {
        sink.report(error.attach(target.worktree().display().to_string()));
    }
    watches
}

pub(super) fn add_worktree_watches(
    target: &SessionTarget,
    watches: &mut HashSet<WatchSpec>,
) -> Result<(), Report<&'static str>> {
    visit_worktree_paths(target, |relative| {
        add_parent_watches(target.worktree(), relative, watches);
    })
    .map_err(|failure| {
        failure
            .cause
            .context("repository watcher path discovery failed")
            .attach(failure.step)
    })
}

fn add_parent_watches(root: &Path, relative: &Path, watches: &mut HashSet<WatchSpec>) {
    if relative
        .components()
        .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return;
    }
    let Some(parent) = relative.parent() else {
        return;
    };
    let mut current = root.to_path_buf();
    for component in parent.components() {
        current.push(component);
        let Ok(metadata) = std::fs::symlink_metadata(&current) else {
            break;
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            break;
        }
        watches.insert(WatchSpec {
            path: current.clone(),
            mode: RecursiveMode::NonRecursive,
        });
    }
}

fn metadata_watches(git_dir: &Path, common_dir: &Path) -> HashSet<WatchSpec> {
    let mut watches = HashSet::new();
    for path in [git_dir, common_dir] {
        if path.is_dir() {
            watches.insert(WatchSpec {
                path: path.to_path_buf(),
                mode: RecursiveMode::NonRecursive,
            });
        }
    }
    {
        let info = common_dir.join("info");
        if std::fs::symlink_metadata(&info).is_ok_and(|metadata| metadata.is_dir()) {
            watches.insert(WatchSpec {
                path: info,
                mode: RecursiveMode::NonRecursive,
            });
        }
    }
    for path in [git_dir.join("refs"), common_dir.join("refs")] {
        if path.is_dir() {
            watches.insert(WatchSpec {
                path,
                mode: RecursiveMode::Recursive,
            });
        }
    }
    watches
}

pub(super) fn replace_watches(
    watcher: &mut impl Watcher,
    installed: &mut HashSet<WatchSpec>,
    desired: HashSet<WatchSpec>,
) -> Result<(), Report<&'static str>> {
    let additions = desired.difference(installed).cloned().collect::<Vec<_>>();
    let mut added: Vec<WatchSpec> = Vec::new();
    for watch in additions {
        if let Err(error) = watcher.watch(&watch.path, watch.mode) {
            for watch in added {
                // Return install failure; rolling back earlier additions is best-effort.
                drop(watcher.unwatch(&watch.path));
            }
            return Err(error)
                .context("repository watcher rebuild failed")
                .attach_with(|| watch.path.display().to_string());
        }
        added.push(watch);
    }
    let removals = installed.difference(&desired).cloned().collect::<Vec<_>>();
    for watch in removals {
        // Backend may drop watch itself when directory disappears.
        if let Err(error) = watcher.unwatch(&watch.path)
            && !matches!(error.kind, ErrorKind::WatchNotFound)
        {
            installed.extend(added);
            return Err(error)
                .context("repository watcher rebuild failed")
                .attach_with(|| watch.path.display().to_string());
        }
        installed.remove(&watch);
    }
    *installed = desired;
    Ok(())
}
