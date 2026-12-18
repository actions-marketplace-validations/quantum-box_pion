//! Attach review-only evidence to an indexed graph. None of these signals
//! is sufficient by itself to omit a test from a plan.
use std::collections::{BTreeMap, VecDeque};

use crate::design;
use crate::experiment::fingerprint;
use crate::mutate;
use crate::observed::{self, Comparison};
use crate::policy::{self, Finding};
use crate::priorities::{self, Candidate, Metrics};
use crate::timeline::{self, Step};
use crate::verification::{self, Job};
use camino::Utf8PathBuf;
use pion::RepoPath;
use pion::symbols::insights::{Insights, Symbol};
use serde::Serialize;

use crate::catalog::Catalog;
use crate::cli::Failure;
use crate::source::{self, Input, match_routine};

#[derive(clap::Args, Default, PartialEq, Eq)]
pub(super) struct Options {
    #[command(flatten)]
    design: design::DesignOptions,
    /// Local, revision-bound function embeddings (JSON). Never sent to a service
    #[arg(long, value_name = "FILE")]
    embeddings: Option<Utf8PathBuf>,
    /// Architecture boundaries in TOML
    #[arg(long, value_name = "FILE")]
    policy: Option<Utf8PathBuf>,
    /// A JSON report from pion mutate
    #[arg(long, value_name = "FILE")]
    mutations: Option<Utf8PathBuf>,
    /// A JSON report from pion trace
    #[arg(long, value_name = "FILE")]
    trace: Option<Utf8PathBuf>,
    /// TOML manifest of invariants and verification inputs
    #[arg(long, value_name = "FILE")]
    checks: Option<Utf8PathBuf>,
    /// External verification results with the recorded revision
    #[arg(long, value_name = "FILE", requires = "checks")]
    check_results: Option<Utf8PathBuf>,
    /// Saved insights JSON reports, oldest first (repeatable)
    #[arg(long, value_name = "FILE")]
    snapshot: Vec<Utf8PathBuf>,
    /// Label this workspace in future comparisons
    #[arg(long, value_name = "NAME")]
    label: Option<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct MutationReview {
    pub baseline_tests: Option<usize>,
    pub mutations: Vec<Edit>,
}

#[derive(Debug, Serialize)]
pub(super) struct Edit {
    #[serde(flatten)]
    pub edit: mutate::Mutation,
    pub current: bool,
    pub function: Option<usize>,
}

#[derive(Debug, Serialize)]
pub(super) struct Review {
    #[serde(flatten)]
    pub graph: Insights,
    pub quality: Quality,
}

#[derive(Debug, Serialize)]
pub(super) struct Quality {
    pub design: design::Design,
    pub similarity: crate::similarity::Analysis,
    pub test_targets: BTreeMap<RepoPath, String>,
    pub inputs: Vec<Input>,
    pub missing_sources: Vec<RepoPath>,
    pub functions: BTreeMap<usize, Metrics>,
    pub single_tests: Vec<Single>,
    /// A sample of executed tests may disagree with the static graph.
    /// Never replace, or silently union, these two sets of witnesses.
    pub observed_single_tests: Vec<Single>,
    pub rules: Vec<Finding>,
    pub mutations: Option<MutationReview>,
    pub candidates: Vec<Candidate>,
    pub checks: Vec<Job>,
    pub trace: Option<Comparison>,
    pub label: Option<String>,
    pub timeline: Vec<Step>,
    pub findings: crate::findings::Findings,
}

#[derive(Debug, Serialize)]
pub(super) struct Single {
    pub test: usize,
    pub functions: Vec<usize>,
}

fn group_single_tests(pairs: impl Iterator<Item = (usize, usize)>) -> Vec<Single> {
    let mut by_test = BTreeMap::<usize, Vec<usize>>::new();
    for (function, test) in pairs {
        by_test.entry(test).or_default().push(function);
    }
    let mut singles: Vec<_> = by_test
        .into_iter()
        .map(|(test, functions)| Single { test, functions })
        .collect();
    singles.sort_by_key(|s| std::cmp::Reverse(s.functions.len()));
    singles
}

fn observed_singles(
    trace: Option<&Comparison>,
    functions: &BTreeMap<usize, Metrics>,
) -> Vec<Single> {
    group_single_tests(trace.iter().flat_map(|sample| {
        sample.nodes.iter().filter_map(|(&id, observation)| {
            if observation.tests.len() != 1 || !functions.contains_key(&id) {
                return None;
            }
            Some((id, *observation.tests.first()?))
        })
    }))
}

fn mutation_review(
    options: &Options,
    hashes: &BTreeMap<&RepoPath, String>,
    graph: &Insights,
    functions: &BTreeMap<usize, Metrics>,
) -> Result<Option<MutationReview>, Failure> {
    Ok(if let Some(path) = &options.mutations {
        let report: mutate::Report = serde_json::from_slice(&std::fs::read(path)?)
            .map_err(|err| format!("{path}: {err}"))?;
        let mutations = report
            .mutations
            .into_iter()
            .map(|edit| {
                let current = hashes.get(&edit.path) == Some(&edit.fingerprint);
                let function = current
                    .then(|| owner(graph, functions, &edit.path, edit.line))
                    .flatten();
                Edit {
                    edit,
                    current,
                    function,
                }
            })
            .collect();
        Some(MutationReview {
            baseline_tests: report.baseline_tests,
            mutations,
        })
    } else {
        None
    })
}
fn survivor_counts(mutations: &Option<MutationReview>) -> BTreeMap<usize, usize> {
    let survivors = mutations
        .iter()
        .flat_map(|r| &r.mutations)
        .filter(|item| item.edit.outcome == mutate::Outcome::Survived)
        .filter_map(|item| item.function);
    let mut survived = BTreeMap::<usize, usize>::new();
    for id in survivors {
        *survived.entry(id).or_default() += 1;
    }
    survived
}

impl Review {
    pub fn new(
        graph: Insights,
        catalog: &Catalog,
        options: &Options,
        lookup: &pion::symbols::insights::Lookup<'_>,
    ) -> Result<Self, Failure> {
        let test_targets: BTreeMap<_, _> = catalog
            .test_targets()
            .into_iter()
            .map(|(p, n)| (p, n.to_owned()))
            .collect();
        let mut inputs = Vec::new();
        let mut routines = BTreeMap::new();
        let mut hashes = BTreeMap::new();
        let mut missing_sources = Vec::new();
        let dirs = catalog.directories();
        let root = &catalog.workspace_root;
        for file in &graph.files {
            let source = root.join(file.path.as_path());
            let parsed = source
                .ancestors()
                .skip(1)
                .find_map(|p| dirs.get(p))
                .and_then(|pkg| {
                    let text = std::fs::read_to_string(&source).ok()?;
                    hashes.insert(&file.path, fingerprint(&text));
                    source::parse(&file.path, &text, &catalog.packages[*pkg], root)
                        .ok()
                        .map(|s| s.align_fields(&text, lookup.uses_byte_columns()))
                });
            let Some(parsed) = parsed else {
                missing_sources.push(file.path.clone());
                continue;
            };
            inputs.extend(parsed.inputs);
            routines.insert(&file.path, parsed.routines);
        }
        inputs.sort_by(|a, b| (&a.site.path, a.site.line).cmp(&(&b.site.path, b.site.line)));
        let roots = witnesses(&graph.symbols, crate::similarity::TEST_LIMIT + 1);
        let mut functions = BTreeMap::new();
        let mut production = BTreeMap::new();
        for &id in &graph.functions {
            let s = &graph.symbols[id];
            let site = s.site.as_ref().expect("functions have source sites");
            let info = routines
                .get(&site.path)
                .and_then(|items| match_routine(items, site.line, &s.name));
            let test_witnesses = roots[id].iter().take(2).copied().collect();
            let test_code =
                test_targets.contains_key(&site.path) || info.is_some_and(|r| r.test_code);
            if let Some(r) = info.filter(|_| !test_code) {
                production.insert(id, r);
            }
            functions.insert(
                id,
                Metrics {
                    complexity: info.map(|r| r.complexity),
                    end: info.map(|r| r.end),
                    test_code,
                    test_witnesses,
                },
            );
        }
        let single_tests = group_single_tests(functions.iter().filter_map(|(&id, m)| {
            let [test] = m.test_witnesses.as_slice() else {
                return None;
            };
            Some((id, *test))
        }));
        let rules = if let Some(path) = &options.policy {
            policy::check(&std::fs::read_to_string(path)?, &graph.files, &inputs)
                .map_err(|err| format!("{path}: {err}"))?
        } else {
            Vec::new()
        };
        let mutations = mutation_review(options, &hashes, &graph, &functions)?;
        let survived = survivor_counts(&mutations);
        let candidates = priorities::rank(&graph, &functions, &survived);
        let trace = if let Some(path) = &options.trace {
            let report = serde_json::from_slice(&std::fs::read(path)?)
                .map_err(|e| format!("{path}: {e}"))?;
            Some(observed::compare(&graph, report, &hashes, &routines)?)
        } else {
            None
        };
        let observed_single_tests = observed_singles(trace.as_ref(), &functions);
        let checks = if let Some(path) = &options.checks {
            verification::load(root, &graph, path, options.check_results.as_deref())?
        } else {
            Vec::new()
        };
        let mut design = design::analyze(
            &graph,
            catalog,
            design::Evidence {
                lookup,
                inputs: &inputs,
                routines: production,
                functions: &functions,
                trace: trace.as_ref(),
                survivors: survived,
                guarantees: design::Guarantees::new(&rules, &checks),
                policies: rules
                    .iter()
                    .map(|r| (r.rule.id.clone(), r.violations))
                    .collect(),
                invariants: checks
                    .iter()
                    .map(|c| (c.id.clone(), c.invariant.clone().unwrap_or_default()))
                    .collect(),
            },
            &options.design,
        )?;
        let similarity = crate::similarity::Analysis::build(
            &graph,
            &mut design,
            &checks,
            &roots,
            options.embeddings.as_deref(),
        )?;
        let changes = graph.history.as_ref().map(|_| {
            graph
                .files
                .iter()
                .map(|f| (f.path.as_path().as_str(), f.changes.unwrap_or_default()))
                .collect()
        });
        let findings = crate::findings::find(&design.modules, changes.as_ref());
        let quality = Quality {
            findings,
            similarity,
            test_targets,
            inputs,
            missing_sources,
            functions,
            single_tests,
            observed_single_tests,
            rules,
            mutations,
            candidates,
            checks,
            trace,
            label: options.label.clone(),
            timeline: timeline::compare(
                &options.snapshot,
                options.label.as_deref(),
                &graph,
                &design,
            )?,
            design,
        };
        Ok(Self { graph, quality })
    }
}

// Choose the innermost indexed function. Two definitions on the same line
// cannot be disambiguated reliably with line-level evidence.
fn owner(
    graph: &Insights,
    functions: &BTreeMap<usize, Metrics>,
    path: &RepoPath,
    line: u32,
) -> Option<usize> {
    let mut matches = functions
        .iter()
        .filter_map(|(&id, m)| {
            let site = graph.symbols[id].site.as_ref()?;
            (&site.path == path && site.line <= line && line <= m.end?).then_some((site.line, id))
        })
        .collect::<Vec<_>>();
    matches.sort_unstable();
    let (at, id) = matches.pop()?;
    (!matches.last().is_some_and(|(other, _)| *other == at)).then_some(id)
}

/// Propagate a bounded number of distinct tests per vertex. The original
/// reachability checks need the first two. The similarity view retains up
/// to its own cap and uses one additional witness to detect overflow.
fn witnesses(nodes: &[Symbol], limit: usize) -> Vec<Vec<usize>> {
    let mut paths = vec![vec![]; nodes.len()];
    let mut dependencies = vec![vec![]; nodes.len()];
    let mut queue = VecDeque::new();
    for (id, node) in nodes.iter().enumerate() {
        if node.test.is_some() {
            paths[id].push(id);
            queue.push_back((id, id));
        }
        for &to in &node.dependents {
            dependencies[to].push(id);
        }
    }
    while let Some((id, test)) = queue.pop_front() {
        for &child in &dependencies[id] {
            if paths[child].len() < limit && !paths[child].contains(&test) {
                paths[child].push(test);
                queue.push_back((child, test));
            }
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    // Exhaust all graphs and sets of test roots on three vertices. Include
    // self references, recursion, diamonds and tests that call other tests.
    #[test]
    fn capped_witnesses_agree_with_full_reachability() {
        for edges in 0..512 {
            for roots in 0..8 {
                let nodes: Vec<_> = (0..3)
                    .map(|id| Symbol {
                        name: id.to_string(),
                        site: None,
                        scenario: None,
                        scenarios: Vec::new(),
                        test: (roots & (1 << id) != 0).then(|| "same_name".into()),
                        dependents: (0..3)
                            .filter(|child| edges & (1 << (id * 3 + child)) != 0)
                            .collect(),
                        next_test: None,
                        next_scenario: None,
                    })
                    .collect();
                let expanded = witnesses(&nodes, crate::similarity::TEST_LIMIT + 1);
                for (id, proof) in witnesses(&nodes, 2).iter().enumerate() {
                    assert_eq!(proof.as_slice(), &expanded[id][..expanded[id].len().min(2)]);
                    let mut seen = BTreeSet::new();
                    let mut stack = vec![id];
                    while let Some(at) = stack.pop() {
                        if seen.insert(at) {
                            stack.extend(&nodes[at].dependents);
                        }
                    }
                    seen.retain(|&id| nodes[id].test.is_some());
                    assert_eq!(proof.len(), seen.len().min(2));
                    assert!(proof.iter().all(|i| seen.contains(i)));
                    assert!(proof.len() < 2 || proof[0] != proof[1]);
                }
            }
        }
    }
}
