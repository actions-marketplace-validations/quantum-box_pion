//! Function neighborhoods. Each source of evidence has its own cosine.
//! No metric from this module can remove a test or block a design review.
mod embedding;
mod sparse;
pub use sparse::{Feature, TEST_LIMIT, idf};

use crate::cli::Failure;
use crate::design::Design;
use crate::verification::Job;
use camino::Utf8Path;
use embedding::Embeddings;
use pion::RepoPath;
use pion::symbols::insights::Insights;
use serde::Serialize;
use sparse::Sparse;
use std::collections::{BTreeMap, BTreeSet};

const NEIGHBORS: usize = 5;

#[derive(Debug, Copy, Clone, clap::ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    Structure,
    Data,
    Tests,
    Specification,
    History,
    Meaning,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Scores<T = f64> {
    structure: Option<T>,
    data: Option<T>,
    tests: Option<T>,
    specification: Option<T>,
    history: Option<T>,
    meaning: Option<T>,
}

impl<T> Scores<T> {
    pub fn get(self, axis: Axis) -> Option<T> {
        match axis {
            Axis::Structure => self.structure,
            Axis::Data => self.data,
            Axis::Tests => self.tests,
            Axis::Specification => self.specification,
            Axis::History => self.history,
            Axis::Meaning => self.meaning,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Pair {
    left: usize,
    right: usize,
    pub direct: bool,
    pub scores: Scores,
    pub shared_counts: Scores<usize>,
    pub shared: Vec<Feature>,
    pub history_pair: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct Analysis {
    formula: &'static str,
    functions: usize,
    structural_vectors: usize,
    dimensions: Dimensions,
    neighbors_per_axis: usize,
    common_features: usize,
    test_limit: usize,
    test_overflow: usize,
    embeddings: Embeddings,
    pairs: Vec<Pair>,
    #[serde(skip)]
    sparse: Sparse,
    #[serde(skip)]
    history: BTreeMap<RepoPath, BTreeMap<RepoPath, (usize, f64)>>,
}

#[derive(Debug, Serialize)]
struct Dimensions {
    structure: usize,
    data: usize,
    tests: usize,
    specification: usize,
}

impl Analysis {
    pub fn build(
        graph: &Insights,
        design: &mut Design,
        checks: &[Job],
        tests: &[Vec<usize>],
        embeddings: Option<&Utf8Path>,
    ) -> Result<Self, Failure> {
        let embeddings = Embeddings::load(embeddings, design)?;
        let sparse = Sparse::collect(graph, design, checks, tests);
        sparse.file_scores(graph, &mut design.modules);
        let [structure, data, tests, specification] = sparse.dimensions;
        let mut result = Self {
            formula: "binary-idf-cosine-v1",
            functions: sparse.rows.len(),
            structural_vectors: sparse.structural_count(),
            dimensions: Dimensions {
                structure,
                data,
                tests,
                specification,
            },
            neighbors_per_axis: NEIGHBORS,
            common_features: sparse.common_features,
            test_limit: TEST_LIMIT,
            test_overflow: sparse.test_overflow,
            sparse,
            embeddings,
            pairs: vec![],
            history: BTreeMap::new(),
        };
        result.index_history(graph);
        Ok(result)
    }

    fn index_history(&mut self, graph: &Insights) {
        let Some(history) = &graph.history else {
            return;
        };
        for (i, pair) in history.pairs.iter().enumerate() {
            let norm = (pair.left_changes as f64 * pair.right_changes as f64).sqrt();
            if norm > 0.0 {
                self.history
                    .entry(pair.left.clone())
                    .or_default()
                    .insert(pair.right.clone(), (i, pair.shared as f64 / norm));
            }
        }
    }

    fn cochange(&self, graph: &Insights, a: usize, b: usize) -> Option<(usize, f64)> {
        let left = &graph.symbols[a].site.as_ref()?.path;
        let right = &graph.symbols[b].site.as_ref()?.path;
        self.history
            .get(left.min(right))?
            .get(left.max(right))
            .copied()
    }

    pub fn measure(&self, graph: &Insights, a: usize, b: usize) -> (Scores, Scores<usize>) {
        let ([structure, data, tests, specification], counts) =
            self.sparse.rows[&a].cosine(&self.sparse.rows[&b]);
        let history = self.cochange(graph, a, b);
        let scores = Scores {
            structure,
            data,
            tests,
            specification,
            history: history.map(|(_, cosine)| cosine),
            meaning: self.embeddings.cosine(a, b),
        };
        let shared = Scores {
            structure: structure.map(|_| counts[sparse::STRUCTURE]),
            data: data.map(|_| counts[sparse::DATA]),
            tests: tests.map(|_| counts[sparse::TESTS]),
            specification: specification.map(|_| counts[sparse::CHECKS]),
            history: history.and_then(|(i, _)| Some(graph.history.as_ref()?.pairs[i].shared)),
            meaning: None,
        };
        (scores, shared)
    }

    pub fn pair(&self, graph: &Insights, a: usize, b: usize) -> Pair {
        let left = &self.sparse.rows[&a];
        let right = &self.sparse.rows[&b];
        let (scores, shared_counts) = self.measure(graph, a, b);
        Pair {
            left: a,
            right: b,
            direct: left.contains(Feature::Reference(b)) || right.contains(Feature::Reference(a)),
            scores,
            shared_counts,
            shared: left.common(right),
            history_pair: self.cochange(graph, a, b).map(|(id, _)| id),
        }
    }

    /// Keep the union of each function's strongest neighbors along each
    /// independent axis. File co-change is context, never a seed on its own.
    pub fn neighborhoods(&mut self, graph: &Insights) {
        // Candidate membership is symmetric. Score each unordered pair
        // once and update both endpoints, keeping only their best entries.
        let mut best = BTreeMap::<usize, [Best; 5]>::new();
        for (&a, row) in &self.sparse.rows {
            let mut candidates = self.sparse.candidates(a);
            self.embeddings.seeds(a, &mut candidates);
            for b in candidates.into_iter().filter(|&b| b > a) {
                let ([structure, data, tests, specification], _) =
                    row.cosine(&self.sparse.rows[&b]);
                let axes = [
                    structure,
                    data,
                    tests,
                    specification,
                    self.embeddings.cosine(a, b),
                ];
                for (left, right) in [(a, b), (b, a)] {
                    for (list, score) in best.entry(left).or_default().iter_mut().zip(axes) {
                        if let Some(value) = score.filter(|n| *n > 0.0) {
                            list.add(right, value);
                        }
                    }
                }
            }
        }
        let mut links = BTreeSet::new();
        for (a, lists) in best {
            for (_, b) in lists.into_iter().flat_map(|list| list.0) {
                links.insert((a.min(b), a.max(b)));
            }
        }
        self.pairs = links
            .into_iter()
            .map(|(a, b)| self.pair(graph, a, b))
            .collect();
    }

    pub fn model(&self) -> Option<&str> {
        self.embeddings.model.as_deref()
    }

    pub fn scoped(&self, ids: &BTreeSet<usize>) -> Vec<serde_json::Value> {
        self.pairs.iter().filter(|p| ids.contains(&p.left) && ids.contains(&p.right))
            .map(|p| serde_json::json!({"left":p.left,"right":p.right,"direct":p.direct,"scores":p.scores,"shared_counts":p.shared_counts}))
            .collect()
    }

    pub fn print(&self) {
        use crate::cli::say;
        say!(
            "Function similarity: {} of {} with structural vectors, {} dimensions, {} neighbor pairs. Use --near FILE:LINE to inspect.",
            self.structural_vectors,
            self.functions,
            self.dimensions.structure,
            self.pairs.len()
        );
        if self.common_features > 0 || self.embeddings.restricted {
            say!("Overview uses a bounded candidate set. Use --near for an exact search.");
        }
    }
}

#[derive(Default)]
struct Best(Vec<(f64, usize)>);
impl Best {
    fn add(&mut self, id: usize, score: f64) {
        // Candidates arrive in ascending symbol ID order, also the tie break.
        let i = self.0.partition_point(|(s, _)| *s >= score);
        if i < NEIGHBORS {
            self.0.insert(i, (score, id));
            self.0.truncate(NEIGHBORS);
        }
    }
}
