use crossbeam_channel::{Receiver, Sender, TrySendError, bounded, unbounded};
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    thread,
};

use crate::{
    app::{Highlighted, SyntaxJob},
    highlight::SyntaxHighlighter,
};

/// Highlights are only useful for the newest selection, so a waiting job is replaced.
const QUEUED_JOBS: usize = 1;
const CACHED_SOURCES: usize = 64;

/// The thread is detached: a parse can run until the highlighter's timeout, holds
/// nothing that needs cleanup, and ends with the process.
pub(super) struct SyntaxWorker {
    jobs: Sender<SyntaxJob>,
    waiting: Receiver<SyntaxJob>,
    pub(super) replies: Receiver<Highlighted>,
}

impl SyntaxWorker {
    pub(super) fn start() -> Self {
        let (jobs, waiting) = bounded(QUEUED_JOBS);
        let (sender, replies) = unbounded();
        let queued = waiting.clone();
        thread::spawn(move || highlight_jobs(&queued, &sender));
        Self {
            jobs,
            waiting,
            replies,
        }
    }

    pub(super) fn submit(&self, job: SyntaxJob) {
        if let Err(TrySendError::Full(job)) = self.jobs.try_send(job) {
            let _ = self.waiting.try_recv();
            let _ = self.jobs.try_send(job);
        }
    }
}

fn highlight_jobs(jobs: &Receiver<SyntaxJob>, replies: &Sender<Highlighted>) {
    let highlighter = SyntaxHighlighter::discover().ok();
    let mut cache = HashMap::new();
    while let Ok(job) = jobs.recv() {
        let mut hasher = DefaultHasher::new();
        job.path.hash(&mut hasher);
        job.text.hash(&mut hasher);
        let key = hasher.finish();
        let syntax = if let Some(cached) = cache.get(&key) {
            Vec::clone(cached)
        } else {
            let syntax = highlighter
                .as_ref()
                .and_then(|highlighter| highlighter.highlight_file(&job.path, &job.text).ok())
                .flatten()
                .unwrap_or_default();
            if cache.len() >= CACHED_SOURCES {
                cache.clear();
            }
            cache.insert(key, syntax.clone());
            syntax
        };
        let reply = Highlighted {
            target: job.target,
            syntax,
        };
        if replies.send(reply).is_err() {
            break;
        }
    }
}
