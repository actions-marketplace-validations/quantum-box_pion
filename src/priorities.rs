//! Surface combinations of review signals without a composite quality score.
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use pion::symbols::insights::Insights;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Metrics {
    pub complexity: Option<usize>,
    pub end: Option<u32>,
    pub test_code: bool,
    /// Zero, one or two distinct witnesses. Two means at least two.
    pub test_witnesses: Vec<usize>,
}

#[derive(Debug, Serialize)]
pub struct Candidate {
    pub function: usize,
    pub reasons: Vec<Signal>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "count", rename_all = "snake_case")]
pub enum Signal {
    Survived(usize),
    Branches(usize),
    Dependents(usize),
    FileChanges(usize),
    CycleReference,
    NoCheck,
    OneTest,
}

impl fmt::Display for Signal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Survived(n) => write!(f, "{n} surviving mutations"),
            Self::Branches(n) => write!(f, "branch complexity {n}"),
            Self::Dependents(n) => write!(f, "{n} direct dependents"),
            Self::FileChanges(n) => write!(f, "{n} file changes"),
            Self::CycleReference => f.write_str("reference inside a file cycle"),
            Self::NoCheck => f.write_str("no static check path"),
            Self::OneTest => f.write_str("one reachable Rust test"),
        }
    }
}

pub fn rank(
    graph: &Insights,
    metrics: &BTreeMap<usize, Metrics>,
    survivors: impl Iterator<Item = usize>,
) -> Vec<Candidate> {
    let mut counts = BTreeMap::<usize, usize>::new();
    for id in survivors {
        *counts.entry(id).or_default() += 1;
    }
    let changes: BTreeMap<_, _> = graph
        .files
        .iter()
        .filter_map(|file| Some((&file.path, file.changes?)))
        .collect();
    // A file can contain many unrelated functions. Require an actual
    // reference inside this function before suggesting it could break a cycle.
    let groups: BTreeMap<_, _> = graph
        .cycles
        .iter()
        .enumerate()
        .flat_map(|(i, g)| g.files.iter().map(move |p| (p, i)))
        .collect();
    let mut cycles = BTreeMap::<_, BTreeSet<u32>>::new();
    for file in &graph.files {
        if let Some(group) = groups.get(&file.path) {
            for edge in &file.dependencies {
                if groups.get(&edge.definition.path) == Some(group) {
                    cycles
                        .entry(&file.path)
                        .or_default()
                        .insert(edge.reference.line);
                }
            }
        }
    }
    let mut results = Vec::new();
    for (&id, m) in metrics {
        if m.test_code {
            continue;
        }
        let node = &graph.symbols[id];
        let file = &node.site.as_ref().unwrap().path;
        let mut reasons = Vec::new();
        if let Some(&n) = counts.get(&id) {
            reasons.push(Signal::Survived(n));
        }
        if let Some(n) = m.complexity.filter(|n| *n >= 10) {
            reasons.push(Signal::Branches(n));
        }
        if node.dependents.len() >= 5 {
            reasons.push(Signal::Dependents(node.dependents.len()));
        }
        let start = node.site.as_ref().unwrap().line;
        if let (Some(lines), Some(end)) = (cycles.get(file), m.end)
            && lines.range(start..=end).next().is_some()
        {
            reasons.push(Signal::CycleReference);
        }
        if reasons.is_empty() {
            continue;
        }
        if let Some(&n) = changes.get(file).filter(|n| **n >= 3) {
            reasons.push(Signal::FileChanges(n));
        }
        if !node.has_check_path() {
            reasons.push(Signal::NoCheck);
        } else if m.test_witnesses.len() == 1 {
            reasons.push(Signal::OneTest);
        }
        if reasons.len() >= 2 || counts.contains_key(&id) {
            results.push(Candidate {
                function: id,
                reasons,
            });
        }
    }
    results.sort_by_key(|c| {
        let node = &graph.symbols[c.function];
        (
            Reverse(counts.get(&c.function).copied().unwrap_or(0)),
            Reverse(c.reasons.len()),
            Reverse(metrics[&c.function].complexity),
            Reverse(node.dependents.len()),
            c.function,
        )
    });
    results
}
