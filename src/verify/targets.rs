//! Resolve Cargo targets once per schedule. Only the partial pass may
//! use historical binary IDs to disambiguate an indexed name.
use super::timing::History;
use pion::symbols::TestName;
use pion::workspace::TestTarget;
use pion::{PackageName, ReferenceGraph, RepoPath, TestPlan, WorkspaceGraph};
use std::collections::{BTreeMap, BTreeSet};

type Roots = BTreeMap<(PackageName, RepoPath), TestTarget>;
type BinaryIds = BTreeMap<(PackageName, Option<String>), TestTarget>;

#[derive(Default)]
pub(super) struct Targets {
    locations: BTreeMap<(PackageName, TestName), Option<TestTarget>>,
    binaries: BinaryIds,
}

#[derive(Default)]
pub(super) struct Filters {
    pub flags: Vec<String>,
    pub library: Option<String>,
    pub witnesses: BTreeSet<String>,
}

impl Targets {
    pub(super) fn resolve(
        graph: &WorkspaceGraph,
        symbols: Option<&ReferenceGraph>,
        plan: &TestPlan,
        partial: bool,
    ) -> Self {
        let Some(symbols) = symbols else {
            return Self::default();
        };
        if !partial
            && !plan
                .crates
                .values()
                .any(|c| c.selection.names().is_some_and(|t| !t.is_empty()))
        {
            return Self::default();
        }
        let roots = graph.test_targets();
        let mut locations = BTreeMap::new();
        for (path, test) in symbols.test_locations() {
            if let Some(name) = &test.name {
                let target = roots
                    .get(&(test.package.clone(), path.clone()))
                    .cloned()
                    .or_else(|| graph.sole_test_target(&test.package));
                locations
                    .entry((test.package.clone(), name.clone()))
                    .and_modify(|v| *v = None)
                    .or_insert(target);
            }
        }
        let binaries = if partial {
            binary_ids(roots)
        } else {
            BinaryIds::new()
        };
        Self {
            locations,
            binaries,
        }
    }

    fn lookup(
        &self,
        package: &PackageName,
        test: &TestName,
        history: Option<&History>,
    ) -> Option<&TestTarget> {
        let known = self.locations.get(&(package.clone(), test.clone()))?;
        known.as_ref().or_else(|| {
            let binary = history?.unique_binary(package.as_str(), test.as_str())?;
            self.binaries
                .get(&(package.clone(), binary.map(str::to_owned)))
        })
    }

    pub(super) fn filters(&self, package: &PackageName, tests: &BTreeSet<TestName>) -> Filters {
        self.for_names(package, tests.iter(), None)
    }

    pub(super) fn probe(
        &self,
        package: &PackageName,
        test: &TestName,
        history: &History,
    ) -> Filters {
        self.for_names(package, std::iter::once(test), Some(history))
    }

    fn for_names<'a>(
        &self,
        package: &PackageName,
        tests: impl ExactSizeIterator<Item = &'a TestName>,
        history: Option<&History>,
    ) -> Filters {
        let count = tests.len();
        let mut known = BTreeSet::new();
        let mut filters = Filters::default();
        for test in tests {
            if let Some(target) = self.lookup(package, test, history) {
                filters.witnesses.insert(witness(target, test));
                known.insert(target);
            }
        }
        // With a partial mapping, let Cargo run all its usual targets. Keep
        // checking known outcomes even on a retry without name filters.
        if filters.witnesses.len() == count {
            if let Some(TestTarget::Library(name)) = known.first()
                && known.len() == 1
            {
                filters.library = Some(name.replace('-', "_"));
            }
            filters.flags = known.into_iter().flat_map(args).collect();
        }
        filters
    }

    /// An entire integration executable already runs its own named tests.
    /// Transfer only uniquely resolved names and still verify each outcome.
    pub(super) fn included_in(
        &self,
        package: &PackageName,
        target: &str,
        tests: &mut BTreeSet<TestName>,
    ) -> BTreeSet<String> {
        let mut witnesses = BTreeSet::new();
        tests.retain(|test| {
            if let Some(found @ TestTarget::Integration(name)) = self.lookup(package, test, None)
                && name == target
            {
                witnesses.insert(witness(found, test));
                return false;
            }
            true
        });
        witnesses
    }
}

fn witness(target: &TestTarget, test: &TestName) -> String {
    let (TestTarget::Library(name) | TestTarget::Binary(name) | TestTarget::Integration(name)) =
        target;
    format!("{}::{test}", name.replace('-', "_"))
}

fn args(target: &TestTarget) -> Vec<String> {
    match target {
        TestTarget::Library(_) => vec!["--lib".into()],
        TestTarget::Integration(name) => vec!["--test".into(), name.clone()],
        TestTarget::Binary(name) => vec!["--bin".into(), name.clone()],
    }
}

// Historical labels are only keys into this table of current Cargo targets.
fn binary_ids(roots: Roots) -> BinaryIds {
    let mut ids = BTreeMap::new();
    for ((package, _), target) in roots {
        let name = match &target {
            TestTarget::Library(_) => None,
            TestTarget::Binary(name) => Some(format!("bin/{name}")),
            TestTarget::Integration(name) => Some(name.clone()),
        };
        ids.entry((package, name))
            .and_modify(|slot| *slot = None)
            .or_insert(Some(target));
    }
    ids.into_iter()
        .filter_map(|(key, target)| Some((key, target?)))
        .collect()
}
