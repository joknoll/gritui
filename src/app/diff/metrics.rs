//! Display measurements derived once from a loaded diff.
use crate::repository::{DiffLineType, FileDiff};
use similar::{ChangeTag, TextDiff};

pub(in crate::app) fn prepare_emphasis(diff: &FileDiff) -> Vec<Vec<(usize, usize)>> {
    let mut result = Vec::new();
    for hunk in &diff.hunks {
        let start = result.len();
        result.extend(std::iter::repeat_with(Vec::new).take(hunk.lines.len()));
        let Some(mut slots) = result.get_mut(start..) else {
            break;
        };
        let mut deletions = None;
        // Pair adjacent deletion and addition runs within a hunk, leaving one slot per row.
        for run in hunk.lines.chunk_by(|a, b| a.line_type == b.line_type) {
            let (Some(first), Some(run_ranges)) = (run.first(), slots.split_off_mut(..run.len()))
            else {
                break;
            };
            let entries = run.iter().zip(run_ranges);
            match first.line_type {
                DiffLineType::Delete => deletions = Some(entries),
                DiffLineType::Add => {
                    if let Some(deletions) = deletions.take() {
                        for ((old, deleted), (new, added)) in deletions.zip(entries) {
                            (*deleted, *added) =
                                changed_word_ranges(&old.content, &new.content).unwrap_or_default();
                        }
                    }
                }
                DiffLineType::Header | DiffLineType::None => deletions = None,
            }
        }
    }
    result
}

type WordRanges = Vec<(usize, usize)>;

fn changed_word_ranges(old: &str, new: &str) -> Option<(WordRanges, WordRanges)> {
    const SIMILARITY_DENOMINATOR: usize = 5;
    let diff = TextDiff::configure().diff_words(old, new);
    let (mut deleted, mut added) = (Vec::new(), Vec::new());
    let (mut old_at, mut new_at, mut unchanged) = (0_usize, 0_usize, 0_usize);
    for change in diff.iter_all_changes() {
        let value = change.value();
        match change.tag() {
            ChangeTag::Equal => {
                unchanged = unchanged.checked_add(value.trim().len())?;
                old_at = old_at.checked_add(value.len())?;
                new_at = new_at.checked_add(value.len())?;
            }
            ChangeTag::Delete => {
                let end = old_at.checked_add(value.len())?;
                deleted.push((old_at, end));
                old_at = end;
            }
            ChangeTag::Insert => {
                let end = new_at.checked_add(value.len())?;
                added.push((new_at, end));
                new_at = end;
            }
        }
    }
    let total = old.trim().len().max(new.trim().len());
    if total == 0 || unchanged < total.div_ceil(SIMILARITY_DENOMINATOR) {
        None
    } else {
        Some((deleted, added))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::{DiffLine, Hunk};

    fn row(line_type: DiffLineType, content: &str) -> DiffLine {
        DiffLine {
            line_type,
            content: content.into(),
            ..DiffLine::default()
        }
    }

    #[test]
    fn emphasis_pairs_adjacent_runs_within_each_hunk() {
        use DiffLineType::{Add, Delete, Header, None};

        let diff = FileDiff {
            hunks: vec![
                Hunk {
                    header_hash: 0,
                    lines: vec![
                        row(Header, "hunk"),
                        row(Delete, "café = old\r\n"),
                        row(Delete, "café = extra"),
                        row(Add, "café = 新\r\n"),
                        row(None, "context"),
                        row(Delete, "café = last"),
                    ],
                },
                Hunk {
                    header_hash: 1,
                    lines: vec![
                        row(Add, "café = first"),
                        row(Delete, "one two"),
                        row(Add, "新 規"),
                    ],
                },
            ],
            ..FileDiff::default()
        };
        assert_eq!(
            prepare_emphasis(&diff),
            [
                vec![],
                vec![(8, 11)],
                vec![],
                vec![(8, 11)],
                vec![],
                vec![],
                vec![],
                vec![],
                vec![]
            ]
        );
    }
}
