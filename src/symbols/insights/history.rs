//! Temporal coupling complements static references. Only paths in the
//! current index are paired, and broad commits are excluded on both sides
//! of the comparison.

use std::collections::{BTreeMap, BTreeSet};

use camino::Utf8Path;

use super::{File, History, Insights, Pair};
use crate::RepoPath;
use crate::git::{self, GitError};

const MAX_FILES: usize = 30;
const MIN_SHARED: usize = 3;

impl Insights {
    /// Read history relative to the same root as the reference graph.
    pub fn add_history(&mut self, root: &Utf8Path, limit: u32) -> Result<(), GitError> {
        let commits = git::rust_history(root, limit)?;
        self.history = Some(summarize(&mut self.files, commits));
        Ok(())
    }
}

fn summarize(files: &mut [File], commits: Vec<(String, Vec<RepoPath>)>) -> History {
    let mut history = History {
        inspected: commits.len(),
        excluded: 0,
        max_files: MAX_FILES,
        min_shared: MIN_SHARED,
        pairs: Vec::new(),
    };
    let ids: BTreeMap<_, _> = files
        .iter()
        .enumerate()
        .map(|(id, file)| (&file.path, id))
        .collect();
    let mut counts = vec![0; files.len()];
    let mut together = BTreeMap::<(usize, usize), Vec<usize>>::new();
    for (index, (_, paths)) in commits.iter().enumerate() {
        if paths.len() > MAX_FILES {
            history.excluded += 1;
            continue;
        }
        let touched: BTreeSet<_> = paths
            .iter()
            .filter_map(|path| ids.get(path).copied())
            .collect();
        for &a in &touched {
            counts[a] += 1;
            for &b in touched.range(a + 1..) {
                let pair = if files[a].path < files[b].path {
                    (a, b)
                } else {
                    (b, a)
                };
                together.entry(pair).or_default().push(index);
            }
        }
    }
    for (file, &count) in files.iter_mut().zip(&counts) {
        file.changes = Some(count);
    }
    for ((a, b), examples) in together {
        let shared = examples.len();
        if shared < MIN_SHARED {
            continue;
        }
        let left = &files[a];
        let right = &files[b];
        let direct_reference = left.depends_on(&right.path) || right.depends_on(&left.path);
        let either = counts[a] + counts[b] - shared;
        history.pairs.push(Pair {
            left: left.path.clone(),
            right: right.path.clone(),
            shared,
            left_changes: counts[a],
            right_changes: counts[b],
            percent: (100 * shared + either / 2) / either,
            direct_reference,
            examples: examples
                .into_iter()
                .take(3)
                .map(|id| commits[id].0.clone())
                .collect(),
        });
    }
    history.pairs.sort_by(|a, b| {
        a.direct_reference
            .cmp(&b.direct_reference)
            .then_with(|| b.percent.cmp(&a.percent))
            .then_with(|| b.shared.cmp(&a.shared))
            .then_with(|| (&a.left, &a.right).cmp(&(&b.left, &b.right)))
    });
    history
}

#[cfg(test)]
mod tests {
    use super::super::{Edge, Site};
    use super::*;

    #[test]
    fn excludes_bulk_edits_and_does_not_infer_a_dependency_from_history() {
        let path = |name: &str| RepoPath::parse(name).unwrap();
        let a = path("a.rs");
        let b = path("b.rs");
        let c = path("c.rs");
        let mut files = [b.clone(), a.clone(), c.clone()].map(|path| File {
            path,
            incoming: 0,
            dependencies: Vec::new(),
            changes: None,
        });
        files[0].dependencies.push(Edge {
            reference: Site {
                path: b.clone(),
                line: 3,
            },
            definition: Site {
                path: a.clone(),
                line: 1,
            },
            symbol: "a".into(),
        });
        let mut commits = vec![
            ("1".into(), vec![a.clone(), b.clone(), c.clone()]),
            ("2".into(), vec![a.clone(), b.clone(), c.clone()]),
            ("3".into(), vec![a.clone(), b.clone(), b.clone()]),
            ("4".into(), vec![a.clone(), c.clone(), path("old.rs")]),
        ];
        commits.push((
            "bulk".into(),
            (0..MAX_FILES)
                .map(|id| path(&format!("{id}.rs")))
                .chain([a.clone(), b.clone(), c.clone()])
                .collect(),
        ));
        let history = summarize(&mut files, commits);
        assert_eq!(history.excluded, 1);
        assert_eq!(history.inspected, 5);
        assert_eq!(files[1].changes, Some(4));
        assert_eq!(history.pairs.len(), 2);
        let pair = &history.pairs[0];
        assert!(!pair.direct_reference);
        assert_eq!(pair.percent, 75);
        assert_eq!((&pair.left, &pair.right), (&a, &c));
        assert_eq!(pair.examples, ["1", "2", "4"]);
        assert!(history.pairs[1].direct_reference);
        assert_eq!(history.pairs[1].right_changes, 3);
    }
}
