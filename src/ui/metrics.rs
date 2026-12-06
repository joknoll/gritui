//! Only panes painted in a frame report new interaction bounds.
use crate::app::RenderMetrics;

#[derive(Default)]
pub(super) struct FrameMeasurements {
    pub(super) history_commit_viewport: Option<(usize, usize)>,
    pub(super) history_tree_height: Option<usize>,
    pub(super) unstaged_height: Option<usize>,
    pub(super) staged_height: Option<usize>,
    pub(super) pager: Option<PagerBounds>,
}

pub(super) struct PagerBounds {
    pub(super) maximum: u16,
    pub(super) page_height: u16,
}

impl FrameMeasurements {
    pub(super) fn merge(self, mut previous: RenderMetrics) -> RenderMetrics {
        if let Some(viewport) = self.history_commit_viewport {
            previous.history_commit_viewport = viewport;
        }
        if let Some(pager) = self.pager {
            previous.pager_max_scroll = pager.maximum;
            previous.pager_page_height = pager.page_height;
        }
        previous.history_tree_height = self.history_tree_height.or(previous.history_tree_height);
        previous.unstaged_height = self.unstaged_height.or(previous.unstaged_height);
        previous.staged_height = self.staged_height.or(previous.staged_height);
        previous
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omitted_measurements_keep_their_last_presented_value() {
        let history = FrameMeasurements {
            history_commit_viewport: Some((9, 20)),
            history_tree_height: Some(11),
            pager: Some(PagerBounds {
                maximum: 3,
                page_height: 7,
            }),
            ..FrameMeasurements::default()
        }
        .merge(RenderMetrics::default());
        let status = FrameMeasurements {
            unstaged_height: Some(12),
            staged_height: Some(0),
            ..FrameMeasurements::default()
        }
        .merge(history);
        assert_eq!(status.history_commit_viewport, (9, 20));
        assert_eq!(status.history_tree_height, Some(11));
        assert_eq!(status.pager_max_scroll, 3);
        assert_eq!(status.pager_page_height, 7);
        assert_eq!(status.unstaged_height, Some(12));
        assert_eq!(status.staged_height, Some(0));
    }
}
