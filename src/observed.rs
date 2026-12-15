//! Join recorded probe IDs to this graph through unchanged, unambiguous
//! definitions. Only compare edges where both endpoints could be observed.
use pion::RepoPath;
use pion::symbols::insights::Insights;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

use crate::cli::Failure;
use crate::source::{Routine, match_routine};
use crate::trace::Report;

#[derive(Debug, Serialize)]
pub struct Comparison {
    pub baseline_tests: usize,
    pub elapsed_ms: u64,
    pub skipped_routines: usize,
    pub skipped_files: Vec<RepoPath>,
    pub unmatched: BTreeSet<RepoPath>,
    pub stale: BTreeSet<RepoPath>,
    pub excluded_probes: usize,
    pub nodes: BTreeMap<usize, Observation>,
    pub links: Vec<Link>,
}

#[derive(Debug, Default, Serialize)]
pub struct Observation {
    pub hits: u64,
    pub tests: BTreeSet<usize>,
}

#[derive(Debug, Serialize)]
pub struct Link {
    pub caller: usize,
    pub callee: usize,
    pub static_reference: bool,
    pub via_command: bool,
    #[serde(flatten)]
    pub observed: Observation,
}

impl Observation {
    fn record(&mut self, hits: u64, test: Option<usize>) -> Result<(), Failure> {
        self.hits = self.hits.checked_add(hits).ok_or("trace count overflow")?;
        self.tests.extend(test);
        Ok(())
    }
}

pub fn compare(
    graph: &Insights,
    report: Report,
    hashes: &BTreeMap<&RepoPath, String>,
    sources: &BTreeMap<&RepoPath, Vec<Routine>>,
) -> Result<Comparison, Failure> {
    let mut locations = BTreeMap::new();
    let test_ids = graph
        .symbols
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.test.as_ref().map(|_| i));
    for id in graph.functions.iter().copied().chain(test_ids) {
        let node = &graph.symbols[id];
        let Some(site) = &node.site else { continue };
        let Some(r) = sources
            .get(&site.path)
            .and_then(|r| match_routine(r, site.line, &node.name))
        else {
            continue;
        };
        locations
            .entry((&site.path, r.line, &r.name))
            .and_modify(|known| *known = None)
            .or_insert(Some(id));
    }
    let mut stale = BTreeSet::new();
    let mut unmatched = BTreeSet::new();
    let mut nodes = BTreeMap::new();
    let mut mapping = Vec::new();
    for probe in &report.probes {
        let key = (&probe.path, probe.line, &probe.name);
        let id = match hashes.get(&probe.path) {
            Some(hash) if *hash != probe.fingerprint => {
                stale.insert(probe.path.clone());
                None
            }
            Some(_) if let Some(Some(id)) = locations.get(&key) => {
                nodes.insert(*id, Observation::default());
                Some(*id)
            }
            _ => {
                unmatched.insert(probe.path.clone());
                None
            }
        };
        mapping.push(id);
    }
    let mut edges = BTreeMap::new();
    for &callee in nodes.keys() {
        for &caller in &graph.symbols[callee].dependents {
            if nodes.contains_key(&caller) {
                edges.insert(
                    (caller, callee),
                    Link {
                        caller,
                        callee,
                        static_reference: true,
                        via_command: false,
                        observed: Observation::default(),
                    },
                );
            }
        }
    }
    let resolve = |i: usize| {
        mapping
            .get(i)
            .copied()
            .ok_or("invalid probe index in trace")
    };
    for call in report.calls {
        let caller = call.caller.map(resolve).transpose()?.flatten();
        let test = call.test.map(resolve).transpose()?.flatten();
        if call.hits == 0 || call.test.is_some_and(|i| !report.probes[i].test) {
            return Err("invalid trace counter or test".into());
        }
        let Some(callee) = resolve(call.callee)? else {
            continue;
        };
        nodes.get_mut(&callee).unwrap().record(call.hits, test)?;
        if let Some(caller) = caller {
            let link = edges.entry((caller, callee)).or_insert_with(|| Link {
                caller,
                callee,
                static_reference: false,
                via_command: false,
                observed: Observation::default(),
            });
            link.via_command |= call.via_command;
            link.observed.record(call.hits, test)?;
        }
    }
    Ok(Comparison {
        baseline_tests: report.baseline_tests,
        elapsed_ms: report.elapsed_ms,
        skipped_routines: report.skipped_routines,
        skipped_files: report.skipped_files,
        stale,
        unmatched,
        excluded_probes: mapping.iter().filter(|p| p.is_none()).count(),
        nodes,
        links: edges.into_values().collect(),
    })
}
