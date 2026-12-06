use crate::repository::WatchTopology;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use rootcause::{Report, prelude::ResultExt};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use super::events::{EventSink, WatchError};

#[derive(Clone, Hash, PartialEq, Eq)]
pub(super) struct WatchSpec {
    pub(super) path: PathBuf,
    pub(super) mode: RecursiveMode,
}

pub(super) fn update_watches(
    watcher: &mut RecommendedWatcher,
    repository: &WatchTopology,
    root: &Path,
    git_dir: &Path,
    common_dir: &Path,
    installed: &mut HashSet<WatchSpec>,
    sink: &mut EventSink,
) {
    let desired = desired_watches(repository, root, git_dir, common_dir, sink);
    if let Err(error) = replace_watches(watcher, installed, desired) {
        sink.report(error);
    }
}

fn desired_watches(
    repository: &WatchTopology,
    root: &Path,
    git_dir: &Path,
    common_dir: &Path,
    sink: &mut EventSink,
) -> HashSet<WatchSpec> {
    let mut watches = HashSet::from([WatchSpec {
        path: root.to_path_buf(),
        mode: RecursiveMode::NonRecursive,
    }]);
    watches.extend(metadata_watches(git_dir, common_dir));
    if let Err(error) = add_worktree_watches(repository, root, &mut watches) {
        sink.report(error.attach(root.display().to_string()));
    }
    watches
}

pub(super) fn add_worktree_watches(
    repository: &WatchTopology,
    root: &Path,
    watches: &mut HashSet<WatchSpec>,
) -> Result<(), Report<WatchError>> {
    repository
        .visit_worktree_paths(|relative| add_parent_watches(root, relative, watches))
        .map_err(|failure| {
            failure
                .cause
                .context(WatchError::Paths)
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

pub(super) fn metadata_watches(git_dir: &Path, common_dir: &Path) -> HashSet<WatchSpec> {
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

fn replace_watches(
    watcher: &mut RecommendedWatcher,
    installed: &mut HashSet<WatchSpec>,
    desired: HashSet<WatchSpec>,
) -> Result<(), Report<WatchError>> {
    let additions = desired.difference(installed).cloned().collect::<Vec<_>>();
    let mut added: Vec<WatchSpec> = Vec::new();
    for watch in additions {
        if let Err(error) = watcher.watch(&watch.path, watch.mode) {
            for watch in added {
                // Return the install failure; rolling back earlier additions is best-effort.
                drop(watcher.unwatch(&watch.path));
            }
            return Err(error)
                .context(WatchError::Rebuild)
                .attach_with(|| watch.path.display().to_string());
        }
        added.push(watch);
    }
    let removals = installed.difference(&desired).cloned().collect::<Vec<_>>();
    for watch in removals {
        if let Err(error) = watcher.unwatch(&watch.path) {
            installed.extend(added);
            return Err(error)
                .context(WatchError::Rebuild)
                .attach_with(|| watch.path.display().to_string());
        }
        installed.remove(&watch);
    }
    *installed = desired;
    Ok(())
}
