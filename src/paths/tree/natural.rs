//! Natural order for browsing, kept apart so path lookups stay byte-sorted.
use super::{Node, NodeId, directory_closed};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

#[derive(Default)]
pub(super) struct NaturalSiblings {
    children: HashMap<Option<NodeId>, Vec<NodeId>>,
}

impl NaturalSiblings {
    pub(super) fn replace<T>(&mut self, nodes: &[Node<T>]) {
        let mut siblings: Vec<_> = nodes.iter().enumerate().collect();
        siblings.sort_unstable_by(|(_, a), (_, b)| {
            a.parent
                .cmp(&b.parent)
                .then_with(|| b.is_directory().cmp(&a.is_directory()))
                .then_with(|| {
                    let a = sibling_name(a);
                    let b = sibling_name(b);
                    natural_cmp(a, b).then_with(|| a.cmp(b))
                })
        });
        self.children.clear();
        for (index, node) in siblings {
            self.children
                .entry(node.parent)
                .or_default()
                .push(NodeId(index));
        }
    }

    pub(super) fn visible<'a, T>(
        &'a self,
        nodes: &'a [Node<T>],
        collapsed: &'a HashSet<Vec<u8>>,
    ) -> impl Iterator<Item = NodeId> + 'a {
        // A stack of sibling iterators gives depth-first order without recursing
        // into arbitrarily deep repository paths or walking closed subtrees.
        let mut stack = Vec::new();
        if let Some(roots) = self.children.get(&None) {
            stack.push(roots.iter());
        }
        std::iter::from_fn(move || {
            while let Some(siblings) = stack.last_mut() {
                let Some(&id) = siblings.next() else {
                    stack.pop();
                    continue;
                };
                if let Some(children) = self.children.get(&Some(id))
                    && let Some(node) = nodes.get(id.0)
                    && !directory_closed(node, collapsed)
                {
                    stack.push(children.iter());
                }
                return Some(id);
            }
            None
        })
    }
}

fn sibling_name<T>(node: &Node<T>) -> &[u8] {
    // A folded `dir/subdir` row sorts as `dir` among its siblings.
    node.label()
        .split(|&byte| byte == b'/')
        .next()
        .unwrap_or_default()
}

fn natural_cmp(mut left: &[u8], mut right: &[u8]) -> Ordering {
    while let ([a, left_rest @ ..], [b, right_rest @ ..]) = (left, right) {
        if a.is_ascii_digit() && b.is_ascii_digit() {
            let (a_digits, a_rest) = take_number(left);
            let (b_digits, b_rest) = take_number(right);
            let order = (a_digits.len(), a_digits).cmp(&(b_digits.len(), b_digits));
            if order != Ordering::Equal {
                return order;
            }
            left = a_rest;
            right = b_rest;
            continue;
        }
        let order = a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase());
        if order != Ordering::Equal {
            return order;
        }
        left = left_rest;
        right = right_rest;
    }
    left.cmp(right)
}

fn take_number(name: &[u8]) -> (&[u8], &[u8]) {
    // Compare significant digits without parsing into a bounded integer.
    let end = name
        .iter()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(name.len());
    let (mut digits, rest) = name.split_at(end);
    while let [b'0', remaining @ ..] = digits {
        digits = remaining;
    }
    (digits, rest)
}

#[cfg(test)]
mod tests {
    use super::natural_cmp;

    #[test]
    fn compares_arbitrary_digit_runs_and_breaks_ties_by_raw_name() {
        let expected: [&[u8]; 11] = [
            b"File2",
            b"file02",
            b"file2",
            b"File10",
            b"Part1a2",
            b"part01a10",
            b"x0",
            b"x000",
            b"x1",
            b"x999999999999999999999999",
            b"x1000000000000000000000000",
        ];
        let mut names = expected;
        names.reverse();
        names.sort_unstable_by(|a, b| natural_cmp(a, b).then_with(|| a.cmp(b)));
        assert_eq!(names, expected);
    }
}
