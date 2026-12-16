//! An exact name can occur in several test executables. Narrow Cargo's
//! targets only when both the source and the target are unambiguous.
use pion::symbols::TestName;
use pion::workspace::TestTarget;
use pion::{PackageName, ReferenceGraph, WorkspaceGraph};
use std::collections::{BTreeMap, BTreeSet};

pub(super) type Targets = BTreeMap<(PackageName, TestName), Option<TestTarget>>;

pub(super) fn resolve(graph: &WorkspaceGraph, symbols: Option<&ReferenceGraph>) -> Targets {
    let Some(symbols) = symbols else {
        return Targets::new();
    };
    let roots = graph.test_targets();
    let mut locations = Targets::new();
    for (path, test) in symbols.test_locations() {
        if let Some(name) = &test.name {
            let flags = roots
                .get(&(test.package.clone(), path.clone()))
                .cloned()
                .or_else(|| graph.sole_test_target(&test.package));
            locations
                .entry((test.package.clone(), name.clone()))
                .and_modify(|v| *v = None)
                .or_insert(flags);
        }
    }
    locations
}

/// A known test target and the name Cargo prints for its test binary.
fn args(target: &TestTarget) -> Vec<String> {
    match target {
        TestTarget::Library(_) => vec!["--lib".into()],
        TestTarget::Integration(name) => vec!["--test".into(), name.clone()],
        TestTarget::Binary(name) => vec!["--bin".into(), name.clone()],
    }
}

#[derive(Default)]
pub(super) struct Filters {
    pub flags: Vec<String>,
    pub library: Option<String>,
    pub witnesses: BTreeSet<String>,
}

pub(super) fn filters(
    targets: &Targets,
    package: &PackageName,
    tests: &BTreeSet<TestName>,
) -> Filters {
    let mut known = BTreeSet::new();
    let mut filters = Filters::default();
    for test in tests {
        let Some(Some(target)) = targets.get(&(package.clone(), test.clone())) else {
            continue;
        };
        let (TestTarget::Library(name) | TestTarget::Binary(name) | TestTarget::Integration(name)) =
            target;
        let binary = name.replace('-', "_");
        filters.witnesses.insert(format!("{binary}::{test}"));
        known.insert(target);
    }
    // With a partial mapping, let Cargo run all its usual targets. Keep
    // checking the known ones, including on a retry without name filters.
    if filters.witnesses.len() == tests.len() {
        if let Some(TestTarget::Library(name)) = known.first()
            && known.len() == 1
        {
            filters.library = Some(name.replace('-', "_"));
        }
        filters.flags = known.into_iter().flat_map(args).collect();
    }
    filters
}
