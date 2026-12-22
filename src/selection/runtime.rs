//! Resolve the test that exercised each routine, including when the test
//! launched a Cargo binary. Evidence can only enlarge a static selection.
use crate::cli::Failure;
use crate::experiment::fingerprint;
use crate::trace::{Call, Probe, Report};
use camino::Utf8Path;
use pion::plan::{Observations, TraceCoverage};
use pion::{ReferenceGraph, RepoPath, SymbolId, WorkspaceGraph};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn load(
    workspace: &WorkspaceGraph,
    graph: &ReferenceGraph,
    file: &Utf8Path,
    read: impl Fn(&RepoPath) -> Option<String>,
) -> Result<Observations, Failure> {
    let report: Report = serde_json::from_slice(&std::fs::read(file)?)?;
    if report.baseline_tests == 0 {
        return Err("trace has no passing baseline tests".into());
    }
    let mut observations = Observations::default();
    observations.coverage.baseline_tests = report.baseline_tests;
    let ids = identify(
        workspace,
        graph,
        &report.probes,
        read,
        &mut observations.coverage,
    )?;
    let command = commands(&report)?;
    for call in report.calls {
        let Some(t) = call.test else { continue };
        let (Some(test), Some(callee)) = (ids[t], ids[call.callee]) else {
            continue;
        };
        if test != callee {
            *observations
                .tests
                .entry(callee.clone())
                .or_default()
                .entry(test.clone())
                .or_default() |= command.contains(&(t, call.callee));
        }
    }
    Ok(observations)
}

fn identify<'g>(
    workspace: &WorkspaceGraph,
    graph: &'g ReferenceGraph,
    probes: &[Probe],
    read: impl Fn(&RepoPath) -> Option<String>,
    coverage: &mut TraceCoverage,
) -> Result<Vec<Option<&'g SymbolId>>, Failure> {
    let mut hashes = BTreeMap::new();
    let mut ids = Vec::with_capacity(probes.len());
    for probe in probes {
        let relative = RepoPath::parse(probe.path.as_path().as_str())?;
        let path = workspace
            .repo_path(relative.as_path().as_str())
            .ok_or("invalid trace path")?;
        let line = probe
            .line
            .checked_sub(1)
            .ok_or("trace lines start at one")?;
        let hash = hashes.entry(path.clone()).or_insert_with(|| {
            if !graph.has_file(&path) {
                return None;
            }
            Some(fingerprint(&read(&path)?))
        });
        if hash.as_ref() == Some(&probe.fingerprint) {
            ids.push(unique_symbol(graph, &path, line, probe));
        } else {
            if hash.is_some() {
                coverage.stale_files.insert(path);
            }
            ids.push(None);
        }
    }
    coverage.matched_probes = ids.iter().flatten().count();
    coverage.excluded_probes = ids.len() - coverage.matched_probes;
    Ok(ids)
}

fn unique_symbol<'g>(
    graph: &'g ReferenceGraph,
    path: &RepoPath,
    line: u32,
    probe: &Probe,
) -> Option<&'g SymbolId> {
    let at = graph.definitions_at_line(path, line);
    let mut candidates = graph
        .callables_named(&probe.name)
        .filter(|id| at.contains(*id) && graph.test(id).is_some() == probe.test);
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first)
}

fn validate(call: &Call, probes: &[Probe]) -> Result<(), Failure> {
    if call.hits == 0
        || call.callee >= probes.len()
        || call.caller.is_some_and(|i| i >= probes.len())
        || call
            .test
            .is_some_and(|i| !probes.get(i).is_some_and(|probe| probe.test))
    {
        return Err("invalid test, probe or hit count in trace".into());
    }
    Ok(())
}

// The boundary marker is on main(), not on all its descendants.
// Propagate within the same test only. Cycles in recorded calls are valid.
fn commands(report: &Report) -> Result<BTreeSet<(usize, usize)>, Failure> {
    let mut children = BTreeMap::<_, Vec<usize>>::new();
    let mut pending = Vec::new();
    for call in &report.calls {
        validate(call, &report.probes)?;
        let Some(test) = call.test else { continue };
        if let Some(caller) = call.caller {
            children
                .entry((test, caller))
                .or_default()
                .push(call.callee);
        }
        if call.via_command {
            pending.push((test, call.callee));
        }
    }
    let mut command = BTreeSet::new();
    while let Some(pair) = pending.pop() {
        if command.insert(pair)
            && let Some(next) = children.get(&pair)
        {
            pending.extend(next.iter().map(|&child| (pair.0, child)));
        }
    }
    Ok(command)
}
