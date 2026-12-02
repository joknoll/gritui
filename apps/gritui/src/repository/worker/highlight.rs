use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use crossbeam_channel::{Receiver, Sender, TrySendError};
use grit_lib::repo_relpath::worktree_abs;
use gritui_highlight::{StyledSpan, SyntaxHighlighter};

use crate::repository::{Completion, FileDiff, SyntaxTarget};

pub(super) struct HighlightJob {
    pub(super) target: SyntaxTarget,
    pub(super) path: String,
    pub(super) diff: FileDiff,
}

pub(super) fn submit_highlight(
    sender: &Sender<HighlightJob>,
    receiver: &Receiver<HighlightJob>,
    job: HighlightJob,
) {
    if let Err(TrySendError::Full(job)) = sender.try_send(job) {
        let _ = receiver.try_recv();
        let _ = sender.try_send(job);
    }
}

pub(super) fn run_highlighter(
    jobs: &Receiver<HighlightJob>,
    completions: &Sender<Completion>,
    stopping: &AtomicBool,
) {
    let highlighter = SyntaxHighlighter::discover().ok();
    let mut cache = HashMap::new();
    while let Ok(job) = jobs.recv() {
        if stopping.load(Ordering::Acquire) {
            break;
        }
        let syntax = highlight_diff(&job.path, &job.diff, highlighter.as_ref(), &mut cache);
        if completions
            .send(Completion::DiffSyntax {
                target: job.target,
                syntax,
            })
            .is_err()
        {
            break;
        }
    }
}

fn highlight_diff(
    path: &str,
    diff: &FileDiff,
    highlighter: Option<&SyntaxHighlighter>,
    cache: &mut HashMap<u64, Vec<Vec<StyledSpan>>>,
) -> Vec<Vec<StyledSpan>> {
    let source = diff
        .hunks
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .map(|line| line.content.as_ref())
        .collect::<Vec<_>>()
        .join("\n");
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    source.hash(&mut hasher);
    let key = hasher.finish();
    if let Some(cached) = cache.get(&key) {
        return cached.clone();
    }
    let syntax = highlighter
        .and_then(|highlighter| {
            let file = worktree_abs(Path::new(""), path);
            highlighter.highlight_file(&file, &source).ok().flatten()
        })
        .unwrap_or_else(|| vec![Vec::new(); source.lines().count().max(1)]);
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(key, syntax.clone());
    syntax
}
