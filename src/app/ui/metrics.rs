//! Only panes painted in a frame report new interaction bounds.
use crate::app::{RenderMetrics, state::PagerBounds};

#[derive(Default)]
pub(super) struct FrameMeasurements {
    pub(super) history_commit_viewport: Option<(usize, usize)>,
    pub(super) history_tree_height: Option<usize>,
    pub(super) unstaged_height: Option<usize>,
    pub(super) staged_height: Option<usize>,
    pub(super) ticket_detail_max_scroll: Option<usize>,
    pub(super) help: Option<PagerBounds>,
    pub(super) operation_log: Option<PagerBounds>,
}

impl FrameMeasurements {
    pub(super) fn merge(self, mut previous: RenderMetrics) -> RenderMetrics {
        if let Some(viewport) = self.history_commit_viewport {
            previous.history_commit_viewport = viewport;
        }
        previous.help = self.help.or(previous.help);
        previous.operation_log = self.operation_log.or(previous.operation_log);
        previous.history_tree_height = self.history_tree_height.or(previous.history_tree_height);
        previous.unstaged_height = self.unstaged_height.or(previous.unstaged_height);
        previous.staged_height = self.staged_height.or(previous.staged_height);
        previous.ticket_detail_max_scroll = self.ticket_detail_max_scroll;
        previous
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omitted_measurements_keep_their_last_presented_value() {
        let first = FrameMeasurements {
            history_tree_height: Some(11),
            unstaged_height: Some(5),
            ..FrameMeasurements::default()
        }
        .merge(RenderMetrics::default());
        let second = FrameMeasurements {
            unstaged_height: Some(12),
            ..FrameMeasurements::default()
        }
        .merge(first);
        assert_eq!(second.history_tree_height, Some(11));
        assert_eq!(second.unstaged_height, Some(12));
    }
}
