//! Verification already has a conservative plan. Rank its exact Cargo
//! jobs without analyzing source again or removing any of the obligations.
use crate::similarity::idf;
use pion::{PackageName, ReferenceGraph, SymbolId, TestName, TestPlan};
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize)]
pub(super) struct Priority {
    pub cosine: f64,
    pub package: PackageName,
    pub changed: SymbolId,
    pub test: String,
}

impl Priority {
    pub fn compare(a: &Option<Self>, b: &Option<Self>) -> Ordering {
        match (a, b) {
            (Some(a), Some(b)) => a.cosine.total_cmp(&b.cosine),
            (None, Some(_)) => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
    }

    pub fn strongest(current: Option<Self>, other: Option<&Self>) -> Option<Self> {
        match (current, other) {
            (Some(c), Some(o)) if o.cosine > c.cosine => Some(o.clone()),
            (None, other) => other.cloned(),
            (c, _) => c,
        }
    }
}

pub(super) fn rank(graph: &ReferenceGraph, plan: &TestPlan) -> BTreeMap<PackageName, Priority> {
    let mut result = BTreeMap::new();
    for ((package, _), score) in scores(graph, plan, false) {
        if let Some(best) = Priority::strongest(result.remove(&package), Some(&score)) {
            result.insert(package, best);
        }
    }
    result
}

/// A partial pass may rank traceable candidates even in a whole-crate run.
pub(super) fn scores(
    graph: &ReferenceGraph,
    plan: &TestPlan,
    partial: bool,
) -> BTreeMap<(PackageName, TestName), Priority> {
    let mut paths = vec![];
    for (package, scope) in &plan.crates {
        let Some(selected) = scope
            .selection
            .names()
            .or_else(|| partial.then_some(&scope.traced_tests))
        else {
            continue;
        };
        for (test, path) in &scope.test_paths {
            if let (Some(changed), Some(endpoint)) = (path.first(), path.last())
                && selected.contains(test)
            {
                paths.push((package, test, changed, endpoint));
            }
        }
    }
    let endpoints = paths.iter().flat_map(|&(_, _, a, b)| [a, b]).collect();
    let vectors = vectors(graph, endpoints);
    let mut result = BTreeMap::new();
    for (package, test, changed, endpoint) in paths {
        let score = Priority {
            cosine: cosine(&vectors[changed], &vectors[endpoint]),
            package: package.clone(),
            test: test.to_string(),
            changed: changed.clone(),
        };
        result.insert((package.clone(), test.clone()), score);
    }
    result
}

type Row<'a> = BTreeMap<&'a SymbolId, f64>;

/// A definition contributes its own ID as well as each reference. A test
/// that directly calls it thus shares a feature even if its body is empty.
/// Retain rows only for endpoints of the selected paths.
fn vectors<'a>(
    graph: &'a ReferenceGraph,
    endpoints: BTreeSet<&'a SymbolId>,
) -> BTreeMap<&'a SymbolId, Row<'a>> {
    let mut rows: BTreeMap<_, _> = endpoints
        .iter()
        .map(|&id| (id, Row::from([(id, 1.0)])))
        .collect();
    if rows.is_empty() {
        return rows;
    }
    let mut vertices = endpoints;
    let mut counts = BTreeMap::<_, usize>::new();
    for (user, target) in graph.reference_edges().filter(|(a, b)| a != b) {
        vertices.extend([user, target]);
        *counts.entry(target).or_default() += 1;
        if let Some(row) = rows.get_mut(user) {
            row.insert(target, 1.0);
        }
    }
    for row in rows.values_mut() {
        for (feature, w) in row {
            *w = idf(
                vertices.len(),
                1 + counts.get(feature).copied().unwrap_or_default(),
            );
        }
    }
    rows
}

fn cosine(left: &Row<'_>, right: &Row<'_>) -> f64 {
    let norm = |row: &Row<'_>| row.values().map(|v| v * v).sum::<f64>().sqrt();
    let dot: f64 = left
        .iter()
        .filter_map(|(id, x)| right.get(id).map(|y| x * y))
        .sum();
    (dot / (norm(left) * norm(right))).min(1.0)
}
