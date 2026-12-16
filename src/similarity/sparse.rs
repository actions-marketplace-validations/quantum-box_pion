//! Binary dimensions are local to one graph. Weight by the inverse frequency
//! of the feature among production functions, then normalize each view.
use crate::design::{Design, Module};
use crate::verification::Job;
use pion::symbols::insights::Insights;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub fn idf(total: usize, frequency: usize) -> f64 {
    1.0 + ((total as f64 + 1.0) / (frequency as f64 + 1.0)).ln()
}

pub const TEST_LIMIT: usize = 64;
const SEED_LIMIT: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum Feature {
    Caller(usize),
    Reference(usize),
    Resource(usize),
    Test(usize),
    Check(usize),
}

pub(super) const STRUCTURE: usize = 0;
pub(super) const DATA: usize = 1;
pub(super) const TESTS: usize = 2;
pub(super) const CHECKS: usize = 3;
const VIEWS: usize = 4;

impl Feature {
    pub fn view(self) -> usize {
        match self {
            Self::Caller(_) | Self::Reference(_) => STRUCTURE,
            Self::Resource(_) => DATA,
            Self::Test(_) => TESTS,
            Self::Check(_) => CHECKS,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Row {
    weights: BTreeMap<Feature, f64>,
    norms: [f64; VIEWS],
}

impl Row {
    fn normalize(&mut self, idf: &BTreeMap<Feature, f64>) {
        for (&f, w) in &mut self.weights {
            *w = idf[&f];
            self.norms[f.view()] += *w * *w;
        }
        for (&f, w) in &mut self.weights {
            *w /= self.norms[f.view()].sqrt();
        }
    }

    pub fn contains(&self, f: Feature) -> bool {
        self.weights.contains_key(&f)
    }

    pub fn cosine(&self, other: &Self) -> ([Option<f64>; VIEWS], [usize; VIEWS]) {
        let mut overlap = [0; VIEWS];
        let mut dot = [0.0; VIEWS];
        let (a, b) = if self.weights.len() < other.weights.len() {
            (self, other)
        } else {
            (other, self)
        };
        for (f, w) in &a.weights {
            if let Some(v) = b.weights.get(f) {
                dot[f.view()] += w * v;
                overlap[f.view()] += 1;
            }
        }
        let scores = std::array::from_fn(|i| {
            (self.norms[i] > 0.0 && other.norms[i] > 0.0).then(|| dot[i].min(1.0))
        });
        (scores, overlap)
    }

    /// Retain at most three examples per kind. Prefer rare shared features.
    pub fn common(&self, other: &Self) -> Vec<Feature> {
        let mut shared: Vec<_> = self
            .weights
            .iter()
            .filter(|(f, _)| other.contains(**f))
            .collect();
        shared.sort_by(|a, b| b.1.total_cmp(a.1).then(a.0.cmp(b.0)));
        let mut counts = [0; VIEWS + 1];
        shared
            .into_iter()
            .filter_map(|(&f, _)| {
                let i = if matches!(f, Feature::Caller(_)) {
                    VIEWS
                } else {
                    f.view()
                };
                counts[i] += 1;
                (counts[i] <= 3).then_some(f)
            })
            .collect()
    }
}

#[derive(Debug, Default)]
pub(super) struct Sparse {
    pub rows: BTreeMap<usize, Row>,
    seeds: BTreeMap<Feature, Vec<usize>>,
    pub dimensions: [usize; VIEWS],
    pub common_features: usize,
    pub test_overflow: usize,
}

impl Sparse {
    pub fn collect(
        graph: &Insights,
        design: &Design,
        checks: &[Job],
        tests: &[Vec<usize>],
    ) -> Self {
        let mut matrix = Self::default();
        for &id in design.profiles.keys() {
            matrix.rows.insert(id, Row::default());
            matrix.add_tests(id, &tests[id]);
        }
        matrix.references(graph);
        for (i, resource) in design.resources.iter().enumerate() {
            for access in &resource.uses {
                matrix.mark(access.function, Feature::Resource(i));
            }
        }
        matrix.checks(checks);
        matrix.normalize();
        matrix
    }

    fn mark(&mut self, id: usize, feature: Feature) {
        if let Some(row) = self.rows.get_mut(&id) {
            row.weights.insert(feature, 1.0);
        }
    }

    fn references(&mut self, graph: &Insights) {
        for (id, s) in graph.symbols.iter().enumerate() {
            for &caller in &s.dependents {
                if caller != id && self.rows.contains_key(&caller) {
                    self.mark(caller, Feature::Reference(id));
                    self.mark(id, Feature::Caller(caller));
                }
            }
        }
    }

    fn checks(&mut self, jobs: &[Job]) {
        for (i, job) in jobs.iter().enumerate() {
            if job.invariant.is_none() {
                continue;
            }
            for input in job.inputs.iter().filter(|input| input.available) {
                for &id in &input.functions {
                    self.mark(id, Feature::Check(i));
                }
            }
        }
    }

    fn add_tests(&mut self, id: usize, tests: &[usize]) {
        if tests.len() > TEST_LIMIT {
            self.test_overflow += 1;
            return;
        }
        for &test in tests {
            self.mark(id, Feature::Test(test));
        }
    }

    fn normalize(&mut self) {
        for (&id, row) in &self.rows {
            for &key in row.weights.keys() {
                self.seeds.entry(key).or_default().push(id);
            }
        }
        let mut weights = BTreeMap::new();
        for (&feature, matches) in &self.seeds {
            self.dimensions[feature.view()] += 1;
            weights.insert(feature, idf(self.rows.len(), matches.len()));
        }
        for row in self.rows.values_mut() {
            row.normalize(&weights);
        }
        // A ubiquitous dimension still counts toward the exact score. Do
        // not let it enumerate a quadratic candidate set for the overview.
        self.seeds.retain(|_, ids| ids.len() <= SEED_LIMIT);
        self.common_features = weights.len() - self.seeds.len();
    }

    pub fn candidates(&self, id: usize) -> BTreeSet<usize> {
        self.rows[&id]
            .weights
            .keys()
            .filter_map(|f| self.seeds.get(f))
            .flatten()
            .copied()
            .collect()
    }

    pub fn structural_count(&self) -> usize {
        self.rows
            .values()
            .filter(|r| r.norms[STRUCTURE] > 0.0)
            .count()
    }

    /// Use qualified symbol names and paths. Line numbers, numeric IDs and
    /// inverse frequencies can change without affecting local references.
    fn fingerprint(&self, graph: &Insights, module: &Module) -> String {
        let key = |id: usize| {
            let symbol = &graph.symbols[id];
            (&symbol.name, symbol.site.as_ref().map(|site| &site.path))
        };
        let mut rows = Vec::new();
        for id in module.components.iter().flatten() {
            let mut features: Vec<_> = self.rows[id]
                .weights
                .keys()
                .filter_map(|&f| match f {
                    Feature::Reference(i) => Some(("out", key(i))),
                    Feature::Caller(i) => Some(("in", key(i))),
                    _ => None,
                })
                .collect();
            if !features.is_empty() {
                features.sort_unstable();
                rows.push((key(*id), features));
            }
        }
        rows.sort_unstable();
        let mut hash = Sha256::new();
        serde_json::to_writer(&mut hash, &rows).expect("serialize symbol names and paths");
        format!("{:x}", hash.finalize())
    }

    /// Mean of every measurable pair, including orthogonal vectors.
    /// Accumulate dot products against the running sum instead of materializing
    /// the N*(N-1)/2 pairs. A missing vector is not an orthogonal vector.
    pub fn file_scores(&self, graph: &Insights, modules: &mut [Module]) {
        for module in modules {
            let mut sum = BTreeMap::<Feature, f64>::new();
            let mut dot = 0.0;
            let mut n = 0usize;
            for id in module.components.iter().flatten() {
                let row = &self.rows[id];
                if row.norms[STRUCTURE] == 0.0 {
                    continue;
                }
                n += 1;
                for (&f, &w) in row.weights.iter().filter(|(f, _)| f.view() == STRUCTURE) {
                    let entry = sum.entry(f).or_default();
                    dot += *entry * w;
                    *entry += w;
                }
            }
            module.vector_functions = n;
            module.structural_fingerprint = (n > 1).then(|| self.fingerprint(graph, module));
            module.structural_similarity_percent =
                (n > 1).then(|| (200.0 * dot / n as f64 / (n - 1) as f64).round() as usize);
        }
    }
}
