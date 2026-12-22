//! The test plan: which tests to run for a change, and why.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::change::{ChangeSet, FileKind, RepoPath};
use crate::checks;
use crate::git::ChangedLine;
use crate::lockfile::LockChange;
use crate::manifest::ManifestChange;
use crate::scenario::{self, Scenario, ScenarioDiagnostic};
use crate::symbols::{ReferenceGraph, SelectionLevel, SymbolId, TestName};
use crate::workspace::{Activation, Dependency, PackageName, WorkspaceError, WorkspaceGraph};

/// Which tests of a crate to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Selection {
    /// Every test of the crate.
    All,
    /// Only the tests the change reaches through the reference graph.
    Tests(BTreeSet<TestName>),
    /// Complete Cargo integration executables, unioned with any other exact names.
    Targets {
        integration: BTreeSet<String>,
        #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
        tests: BTreeSet<TestName>,
    },
}

impl Selection {
    pub fn names(&self) -> Option<&BTreeSet<TestName>> {
        match self {
            Self::All => None,
            Self::Tests(names) | Self::Targets { tests: names, .. } => Some(names),
        }
    }

    pub fn integration(&self) -> impl Iterator<Item = &str> {
        let targets = match self {
            Self::Targets { integration, .. } => Some(integration),
            _ => None,
        };
        targets.into_iter().flatten().map(String::as_str)
    }
}

/// Why a crate's tests were selected. Every selection carries its reasons so
/// that the plan can be explained and audited.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum Reason {
    /// A file of the crate changed.
    FileChanged { path: RepoPath },
    /// Cargo test root or explicit test input, isolated to these executables.
    IntegrationTarget {
        path: RepoPath,
        targets: BTreeSet<String>,
    },
    /// The crate depends on a crate that changed.
    DependsOnCrate { package: PackageName },
    /// The crate depends on an external package that `Cargo.lock` now
    /// resolves differently. `features` are the crate's own features that
    /// turn on the optional dependencies leading to it; empty when the
    /// crate's default features already do.
    DependsOnExternal {
        name: String,
        version: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        features: Vec<String>,
    },
    /// The crate is built from a package whose entry in the root manifest's
    /// `[workspace.dependencies]` changed.
    DependsOnWorkspaceDependency { name: String },
    /// A test refers, directly or through other definitions, to a changed
    /// definition.
    Reaches { changed: SymbolId },
    /// Positive evidence from an actual test. Absence is never grounds for omission.
    Observed {
        through: SymbolId,
        test: TestName,
        via_command: bool,
    },
    /// Selection could not be narrowed and fell back to something wider.
    FellBack { cause: FallbackCause },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "cause", rename_all = "snake_case")]
pub enum FallbackCause {
    /// A file that changes how every crate builds.
    WorkspaceGlobal { path: RepoPath },
    /// No matching pair of Git line changes and indexed file. For example,
    /// an untracked file may be indexed but has no Git diff hunks.
    NotInIndex { path: RepoPath },
    /// A changed line is outside every definition: an import, an attribute,
    /// an `impl` header, a macro call. `line` is one-based.
    OutsideDefinitions { path: RepoPath, line: u32 },
    /// A reached test's name cannot be derived from its symbol.
    UnnamedTest { test: SymbolId },
    /// The crate's references could not be recorded, and the change touches
    /// the crate or one it depends on.
    NotRecorded { package: PackageName },
    /// A production edit had a definition but no reference path to a check.
    NoRunnableReferences,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CratePlan {
    pub selection: Selection,
    pub reasons: Vec<Reason>,
    /// Features of the crate to turn on when running its tests, by name:
    /// without them the build does not include what the reasons name.
    /// Empty when the default features are enough.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub features: BTreeSet<String>,
    /// Individually traceable candidates when the complete selection is All.
    /// Consumers may run these as a partial check without satisfying the plan.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub traced_tests: BTreeSet<TestName>,
    /// One reference path per traced test, from the changed
    /// definition to the test's definition.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub test_paths: BTreeMap<TestName, Vec<SymbolId>>,
}

/// Why an API scenario was selected.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum ScenarioReason {
    /// The scenario file itself changed.
    FileChanged,
    /// A handler the scenario calls refers to a changed definition.
    Reaches {
        changed: SymbolId,
        handler: SymbolId,
    },
    /// The route's path constant or the definition registering it changed.
    RouteRegistrationChanged { symbol: SymbolId },
    /// The crate under test runs all its tests, so the change could not be
    /// traced to handlers.
    CrateNotNarrowed { package: PackageName },
    /// A request of the scenario could not be tied to a handler, and the
    /// crate under test is affected by the change.
    Untraced { package: PackageName },
}

/// The checks and tests to run for one [`ChangeSet`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TestPlan {
    /// Crates whose tests run. Crates not listed run nothing.
    pub crates: BTreeMap<PackageName, CratePlan>,
    /// API scenarios to run. Scenarios not listed are skipped.
    pub scenarios: BTreeMap<RepoPath, Vec<ScenarioReason>>,
    /// Untraced requests grouped by cause, including from scenarios this
    /// change did not select. Most affected scenarios come first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scenario_diagnostics: Vec<ScenarioDiagnostic>,
    /// Decisions for every verification check in the manifest.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub checks: BTreeMap<String, checks::Decision>,
    /// Changed files no rule covers. They select no test; a caller that gates
    /// a deployment on this plan should treat a non-empty list as a failure.
    pub uncovered: Vec<RepoPath>,
    /// Declared documentation outside Rust scope. Verification checks still see these inputs.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub documentation: BTreeSet<RepoPath>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub scopes: Scopes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<TraceCoverage>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceCoverage {
    pub baseline_tests: usize,
    pub matched_probes: usize,
    pub excluded_probes: usize,
    pub stale_files: BTreeSet<RepoPath>,
}

/// Positive test observations keyed by callee, then test. True marks a CLI path.
#[derive(Default)]
pub struct Observations {
    pub coverage: TraceCoverage,
    pub tests: BTreeMap<SymbolId, BTreeMap<SymbolId, bool>>,
}

/// How a changed line outside a function was resolved against the index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    pub kind: ScopeKind,
    pub definitions: BTreeSet<SymbolId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeKind {
    Import,
    Module,
    Impl,
}

/// One-based lines, mirroring fallback diagnostics.
pub type Scopes = BTreeMap<RepoPath, BTreeMap<u32, Scope>>;

/// What narrowing inside a crate needs: the reference graph and the changed
/// lines of each file.
pub struct Narrowing<'a> {
    pub symbols: &'a ReferenceGraph,
    pub lines: &'a BTreeMap<RepoPath, Vec<ChangedLine>>,
}

#[derive(Default)]
struct ReachedTests {
    integration: BTreeSet<String>,
    paths: BTreeMap<TestName, Vec<SymbolId>>,
    reasons: BTreeSet<Reason>,
}

type Whole = BTreeMap<PackageName, BTreeSet<Reason>>;

/// Accumulate each file's obligations before walking the graph. Keep the
/// reasons for package-wide runs separate from finer, traceable candidates.
#[derive(Default)]
struct Affected {
    whole: Whole,
    origins: BTreeSet<PackageName>,
    production: BTreeMap<PackageName, BTreeSet<SymbolId>>,
    narrowed_crates: BTreeSet<PackageName>,
    changed_symbols: BTreeSet<SymbolId>,
    tests: BTreeMap<PackageName, ReachedTests>,
    uncovered: Vec<RepoPath>,
    documentation: BTreeSet<RepoPath>,
}

impl Affected {
    fn whole_input(&mut self, package: &PackageName, path: &RepoPath) {
        self.origins.insert(package.clone());
        self.whole
            .entry(package.clone())
            .or_default()
            .insert(Reason::FileChanged { path: path.clone() });
    }

    fn target(&mut self, package: &PackageName, path: &RepoPath, targets: &BTreeSet<String>) {
        let tests = self.tests.entry(package.clone()).or_default();
        tests.integration.extend(targets.iter().cloned());
        tests.reasons.insert(Reason::IntegrationTarget {
            path: path.clone(),
            targets: targets.clone(),
        });
    }

    fn attribute(
        &mut self,
        package: &PackageName,
        graph: &ReferenceGraph,
        edits: BTreeSet<SymbolId>,
        fallback: Option<FallbackCause>,
    ) {
        if let Some(cause) = fallback {
            self.origins.insert(package.clone());
            self.whole
                .entry(package.clone())
                .or_default()
                .insert(Reason::FellBack { cause });
        } else {
            self.narrowed_crates.insert(package.clone());
            for symbol in edits.iter().filter(|id| graph.test(id).is_none()) {
                self.production
                    .entry(package.clone())
                    .or_default()
                    .insert(symbol.clone());
            }
        }
        self.changed_symbols.extend(edits);
    }
}

// Keep the finer scope for changes to test helpers when every affected
// definition can be traced to a named test in the reference graph.
fn exact_test_edit(graph: &ReferenceGraph, edits: &BTreeSet<SymbolId>) -> bool {
    if edits.is_empty() {
        return false;
    }
    let covered = graph
        .trace_affected_by(edits)
        .origins_leading_to(|id| graph.test(id).is_some_and(|test| test.name.is_some()));
    edits.iter().all(|id| covered.contains(id))
}

fn assemble(
    whole: Whole,
    mut tests: BTreeMap<PackageName, ReachedTests>,
) -> BTreeMap<PackageName, CratePlan> {
    let mut crates = BTreeMap::new();
    for (package, mut reasons) in whole {
        let features = reasons
            .iter()
            .filter_map(|reason| match reason {
                Reason::DependsOnExternal { features, .. } => Some(features),
                _ => None,
            })
            .flatten()
            .cloned()
            .collect();
        let traced = tests.remove(&package).unwrap_or_default();
        reasons.extend(
            traced
                .reasons
                .into_iter()
                .filter(|r| matches!(r, Reason::Observed { .. })),
        );
        let plan = CratePlan {
            selection: Selection::All,
            reasons: reasons.into_iter().collect(),
            features,
            traced_tests: traced.paths.keys().cloned().collect(),
            test_paths: traced.paths,
        };
        crates.insert(package, plan);
    }
    for (package, traced) in tests {
        let names = traced.paths.keys().cloned().collect();
        let selection = if traced.integration.is_empty() {
            Selection::Tests(names)
        } else {
            Selection::Targets {
                integration: traced.integration,
                tests: names,
            }
        };
        let plan = CratePlan {
            selection,
            reasons: traced.reasons.into_iter().collect(),
            features: BTreeSet::new(),
            traced_tests: BTreeSet::new(),
            test_paths: traced.paths,
        };
        crates.insert(package, plan);
    }
    crates
}

/// File-level evidence checked against the checkout being planned.
#[derive(Default)]
pub struct InputRoles {
    pub documentation: BTreeSet<RepoPath>,
    pub integrations: BTreeMap<RepoPath, BTreeSet<String>>,
    /// These roots also feed other executables. An index may list only one instance.
    pub shared_roots: BTreeSet<RepoPath>,
}

/// Builds a [`TestPlan`]. Each optional input narrows the plan further;
/// without any, a changed crate and its dependents run all their tests.
pub struct Planner<'a> {
    graph: &'a WorkspaceGraph,
    lock_change: Option<&'a LockChange>,
    manifest_change: Option<&'a ManifestChange>,
    deployables: Option<&'a BTreeSet<PackageName>>,
    narrowing: Option<Narrowing<'a>>,
    scenarios: &'a [Scenario],
    scenario_roots: &'a [RepoPath],
    roles: Option<&'a InputRoles>,
    scopes: Scopes,
    observed: Option<Observations>,
}

impl<'a> Planner<'a> {
    pub fn new(graph: &'a WorkspaceGraph) -> Self {
        Self {
            graph,
            lock_change: None,
            manifest_change: None,
            deployables: None,
            narrowing: None,
            scenarios: &[],
            scenario_roots: &[],
            roles: None,
            scopes: Scopes::new(),
            observed: None,
        }
    }

    pub fn with_observations(mut self, data: Observations) -> Self {
        self.observed = Some(data);
        self
    }

    pub fn with_scopes(mut self, scopes: Scopes) -> Self {
        self.scopes = scopes;
        self
    }

    pub fn with_input_roles(mut self, roles: &'a InputRoles) -> Self {
        self.roles = Some(roles);
        self
    }

    /// Narrows a `Cargo.lock` change to the crates that depend on the
    /// packages it touches.
    pub fn with_lock_change(mut self, change: &'a LockChange) -> Self {
        self.lock_change = Some(change);
        self
    }

    /// Narrows a change to the root `Cargo.toml` to the crates built from
    /// the `[workspace.dependencies]` entries it touches.
    pub fn with_manifest_change(mut self, change: &'a ManifestChange) -> Self {
        self.manifest_change = Some(change);
        self
    }

    /// Judges a `Cargo.lock` change by what these binaries ship, built with
    /// their default features: a changed package they do not contain selects
    /// nothing, and a crate is selected only with features they turn on.
    /// For a plan that tests one deployable; it does not drop crates the
    /// binaries are not built from (see [`TestPlan::restrict_to`]).
    pub fn for_deployables(mut self, packages: &'a BTreeSet<PackageName>) -> Self {
        self.deployables = Some(packages);
        self
    }

    /// Narrows a change inside a crate to the tests that reach it.
    pub fn with_narrowing(mut self, narrowing: Narrowing<'a>) -> Self {
        self.narrowing = Some(narrowing);
        self
    }

    /// Selects among these scenarios. `roots` are the directories that hold
    /// scenario files: a change under one selects scenarios, not crates.
    pub fn with_scenarios(mut self, scenarios: &'a [Scenario], roots: &'a [RepoPath]) -> Self {
        self.scenarios = scenarios;
        self.scenario_roots = roots;
        self
    }

    pub fn plan(&self, changes: &ChangeSet) -> Result<TestPlan, WorkspaceError> {
        let Affected {
            mut whole,
            mut origins,
            production,
            narrowed_crates,
            changed_symbols,
            mut tests,
            uncovered,
            documentation,
        } = self.collect_files(changes)?;
        let reached = self
            .narrowing
            .as_ref()
            .map(|narrowing| narrowing.symbols.trace_affected_by(&changed_symbols))
            .unwrap_or_default();
        self.check_coverage(&reached, &production, &mut origins, &mut whole);

        for (package, dependency) in self.graph.affected_by(&origins)? {
            if let Dependency::DependsOn(origin) = dependency {
                whole
                    .entry(package)
                    .or_default()
                    .insert(Reason::DependsOnCrate { package: origin });
            }
        }

        self.include_unrecorded(&narrowed_crates, &mut whole)?;
        // Observations can add tests but never suppress a static coverage fallback.
        self.record_tests(&reached, &mut tests, &mut whole);

        let scenario_origins = if self.scenarios.is_empty() {
            BTreeMap::new()
        } else {
            reached
                .origins()
                .map(|(symbol, origin)| (symbol.clone(), origin.clone()))
                .collect()
        };
        let scenarios =
            self.select_scenarios(changes, &whole, &origins, &production, &scenario_origins)?;

        let crates = assemble(whole, tests);
        Ok(TestPlan {
            crates,
            scenarios,
            scenario_diagnostics: scenario::diagnostics(self.scenarios),
            checks: BTreeMap::new(),
            uncovered,
            documentation,
            scopes: self.scopes.clone(),
            trace: self.observed.as_ref().map(|o| o.coverage.clone()),
        })
    }

    fn collect_files(&self, changes: &ChangeSet) -> Result<Affected, WorkspaceError> {
        let mut affected = Affected::default();
        // Scenario files are handled by select_scenarios, independently of Rust targets.
        let inputs = changes
            .files()
            .iter()
            .filter(|file| !self.is_scenario_file(&file.path));
        for file in inputs {
            let path = &file.path;
            match &file.kind {
                FileKind::WorkspaceGlobal => self.global_input(path, &mut affected.whole)?,
                FileKind::Outside => affected.uncovered.push(path.clone()),
                FileKind::CrateManifest { package } => affected.whole_input(package, path),
                FileKind::CrateData { .. }
                    if self.roles.is_some_and(|r| r.documentation.contains(path)) =>
                {
                    affected.documentation.insert(path.clone());
                }
                FileKind::CrateData { package } => self.package_input(&mut affected, package, path),
                FileKind::RustSource { package } => self.source_input(&mut affected, package, path),
            }
        }
        Ok(affected)
    }

    fn global_input(&self, path: &RepoPath, whole: &mut Whole) -> Result<(), WorkspaceError> {
        let narrowed = if self.graph.lockfile().as_ref() == Some(path) {
            self.lock_dependents(whole)?
        } else if self.graph.root_manifest().as_ref() == Some(path) {
            self.manifest_dependents(whole)?
        } else {
            false
        };
        if !narrowed {
            let cause = FallbackCause::WorkspaceGlobal { path: path.clone() };
            for package in self.graph.packages() {
                whole.entry(package).or_default().insert(Reason::FellBack {
                    cause: cause.clone(),
                });
            }
        }
        Ok(())
    }

    fn integration(&self, path: &RepoPath) -> Option<&BTreeSet<String>> {
        self.roles?
            .integrations
            .get(path)
            .filter(|names| !names.is_empty())
    }

    fn package_input(&self, affected: &mut Affected, package: &PackageName, path: &RepoPath) {
        if let Some(targets) = self.integration(path) {
            affected.target(package, path, targets);
        } else {
            affected.whole_input(package, path);
        }
    }

    fn source_input(&self, affected: &mut Affected, package: &PackageName, path: &RepoPath) {
        if self.roles.is_some_and(|r| r.shared_roots.contains(path)) {
            return affected.whole_input(package, path);
        }
        let Some(narrowing) = &self.narrowing else {
            return self.package_input(affected, package, path);
        };
        let (edits, fallback) = self.attribute(path);
        if let Some(targets) = self.integration(path)
            && (fallback.is_some() || !exact_test_edit(narrowing.symbols, &edits))
        {
            affected.target(package, path, targets);
            return;
        }
        affected.attribute(package, narrowing.symbols, edits, fallback);
    }

    fn check_coverage(
        &self,
        reached: &crate::symbols::ReferenceReach<'_>,
        production: &BTreeMap<PackageName, BTreeSet<SymbolId>>,
        origins: &mut BTreeSet<PackageName>,
        whole: &mut Whole,
    ) {
        // Only actual paths count. An unrelated test, whole-crate run or
        // changed scenario must not hide a gap in the reference graph.
        if let Some(narrowing) = &self.narrowing
            && narrowing.symbols.selection_level() == SelectionLevel::All
            && !production.is_empty()
        {
            let handlers: BTreeSet<_> = self.scenarios.iter().flat_map(|s| &s.handlers).collect();
            let mut covered = reached.origins_leading_to(|symbol| {
                narrowing.symbols.test(symbol).is_some() || handlers.contains(symbol)
            });
            // Route registrations select scenarios only when edited directly.
            covered.extend(self.scenarios.iter().flat_map(|s| &s.path_definitions));
            for (package, edits) in production {
                if edits.iter().any(|symbol| !covered.contains(symbol)) {
                    origins.insert(package.clone());
                    whole
                        .entry(package.clone())
                        .or_default()
                        .insert(Reason::FellBack {
                            cause: FallbackCause::NoRunnableReferences,
                        });
                }
            }
        }
    }

    fn include_unrecorded(
        &self,
        narrowed_crates: &BTreeSet<PackageName>,
        whole: &mut Whole,
    ) -> Result<(), WorkspaceError> {
        // A crate whose references were not recorded cannot be narrowed: when
        // a narrowed change touches it or anything it depends on, it runs
        // every test.
        if let Some(narrowing) = &self.narrowing {
            let unrecorded = narrowing.symbols.unrecorded();
            if !unrecorded.is_empty() {
                for package in self.graph.affected_by(narrowed_crates)?.into_keys() {
                    if unrecorded.contains(&package) {
                        let cause = FallbackCause::NotRecorded {
                            package: package.clone(),
                        };
                        whole
                            .entry(package)
                            .or_default()
                            .insert(Reason::FellBack { cause });
                    }
                }
            }
        }

        Ok(())
    }

    fn record_tests(
        &self,
        reached: &crate::symbols::ReferenceReach<'_>,
        tests: &mut BTreeMap<PackageName, ReachedTests>,
        whole: &mut Whole,
    ) {
        let Some(narrowing) = &self.narrowing else {
            return;
        };
        for (symbol, origin) in reached.origins() {
            let mut record = |endpoint: &SymbolId, via: Option<bool>| {
                let Some(test) = narrowing.symbols.test(endpoint) else {
                    return;
                };
                let Some(name) = &test.name else {
                    let cause = FallbackCause::UnnamedTest {
                        test: endpoint.clone(),
                    };
                    whole
                        .entry(test.package.clone())
                        .or_default()
                        .insert(Reason::FellBack { cause });
                    return;
                };
                let traced = tests.entry(test.package.clone()).or_default();
                traced.paths.entry(name.clone()).or_insert_with(|| {
                    let mut path = reached.path_to(symbol);
                    if via.is_some() {
                        path.push(endpoint.clone());
                    }
                    path
                });
                traced.reasons.insert(match via {
                    Some(via_command) => Reason::Observed {
                        through: symbol.clone(),
                        test: name.clone(),
                        via_command,
                    },
                    None => Reason::Reaches {
                        changed: origin.clone(),
                    },
                });
            };
            record(symbol, None);
            if let Some(observed) = self.observed.as_ref().and_then(|o| o.tests.get(symbol)) {
                for (test, &via_command) in observed {
                    record(test, Some(via_command));
                }
            }
        }
    }

    fn is_scenario_file(&self, path: &RepoPath) -> bool {
        self.scenario_roots
            .iter()
            .any(|root| path.as_path().starts_with(root.as_path()))
    }

    /// Adds the crates that depend on the packages a lockfile change touches.
    /// Returns `false` when the change cannot be narrowed.
    fn lock_dependents(&self, whole: &mut Whole) -> Result<bool, WorkspaceError> {
        let Some(LockChange::Packages(packages)) = self.lock_change else {
            return Ok(false);
        };
        let shipped = match self.deployables {
            Some(packages) => Some(self.graph.shipped(packages)?),
            None => None,
        };
        let mut selected = Vec::new();
        for package in packages {
            let dependents = self.graph.dependents_of_external(
                &package.name,
                &package.version,
                shipped.as_ref(),
            )?;
            // A package the graph does not know cannot be traced.
            let Some(dependents) = dependents else {
                return Ok(false);
            };
            selected.push((package, dependents));
        }
        for (package, dependents) in selected {
            for (dependent, activation) in dependents {
                let features = match activation {
                    Activation::Default => Vec::new(),
                    Activation::Features(features) => features,
                };
                whole
                    .entry(dependent)
                    .or_default()
                    .insert(Reason::DependsOnExternal {
                        name: package.name.clone(),
                        version: package.version.clone(),
                        features,
                    });
            }
        }
        Ok(true)
    }

    /// Adds the crates built from the `[workspace.dependencies]` entries a
    /// root manifest change touches. Returns `false` when the change cannot
    /// be narrowed.
    fn manifest_dependents(&self, whole: &mut Whole) -> Result<bool, WorkspaceError> {
        let Some(ManifestChange::Dependencies(names)) = self.manifest_change else {
            return Ok(false);
        };
        for name in names {
            for dependent in self.graph.dependents_of_named(name)? {
                whole
                    .entry(dependent)
                    .or_default()
                    .insert(Reason::DependsOnWorkspaceDependency { name: name.clone() });
            }
        }
        Ok(true)
    }

    /// The definitions the changed lines of `path` belong to.
    fn attribute(&self, path: &RepoPath) -> (BTreeSet<SymbolId>, Option<FallbackCause>) {
        let mut symbols = BTreeSet::new();
        let Some((narrowing, lines)) = self.narrowing.as_ref().and_then(|narrowing| {
            narrowing
                .lines
                .get(path)
                .filter(|_| narrowing.symbols.has_file(path))
                .map(|lines| (narrowing, lines))
        }) else {
            return (
                symbols,
                Some(FallbackCause::NotInIndex { path: path.clone() }),
            );
        };
        let mut fallback = None;
        for changed in lines {
            if changed.gap_to.is_none()
                && let Some(scope) = self
                    .scopes
                    .get(path)
                    .and_then(|lines| lines.get(&(changed.line + 1)))
                && !scope.definitions.is_empty()
            {
                symbols.extend(scope.definitions.iter().cloned());
                continue;
            }
            let mut owners = narrowing.symbols.definitions_at_line(path, changed.line);
            // A change between two lines is inside a definition only when
            // both lines are.
            if let Some(next) = changed.gap_to {
                let after = narrowing.symbols.definitions_at_line(path, next);
                owners.retain(|owner| after.contains(owner));
            }
            if !owners.is_empty() {
                symbols.extend(owners.into_iter().cloned());
            } else if !is_blank_or_comment(changed) {
                fallback.get_or_insert_with(|| FallbackCause::OutsideDefinitions {
                    path: path.clone(),
                    line: changed.line + 1,
                });
            }
        }
        (symbols, fallback)
    }

    fn select_scenarios(
        &self,
        changes: &ChangeSet,
        whole: &Whole,
        origins: &BTreeSet<PackageName>,
        production: &BTreeMap<PackageName, BTreeSet<SymbolId>>,
        reached: &BTreeMap<SymbolId, SymbolId>,
    ) -> Result<BTreeMap<RepoPath, Vec<ScenarioReason>>, WorkspaceError> {
        if self.scenarios.is_empty() {
            return Ok(BTreeMap::new());
        }
        let changed_paths: BTreeSet<&RepoPath> =
            changes.files().iter().map(|file| &file.path).collect();
        // Every crate the change touches at all, narrowed or not. A crate
        // whose only changes are inside test functions is left out: a test
        // is not part of the binary a scenario talks to.
        let touched = origins.iter().chain(production.keys()).cloned().collect();
        let mut affected: BTreeSet<PackageName> =
            self.graph.affected_by(&touched)?.into_keys().collect();
        affected.extend(whole.keys().cloned());

        let mut selected = BTreeMap::new();
        for scenario in self.scenarios {
            let mut reasons = BTreeSet::new();
            if changed_paths.contains(&scenario.path) {
                reasons.insert(ScenarioReason::FileChanged);
            }
            for handler in &scenario.handlers {
                if let Some(origin) = reached.get(handler) {
                    reasons.insert(ScenarioReason::Reaches {
                        changed: origin.clone(),
                        handler: handler.clone(),
                    });
                }
            }
            for symbol in &scenario.path_definitions {
                if reached.get(symbol) == Some(symbol) {
                    reasons.insert(ScenarioReason::RouteRegistrationChanged {
                        symbol: symbol.clone(),
                    });
                }
            }
            if let Some(package) = &scenario.package {
                if whole.contains_key(package) {
                    reasons.insert(ScenarioReason::CrateNotNarrowed {
                        package: package.clone(),
                    });
                } else if scenario.untraced && affected.contains(package) {
                    reasons.insert(ScenarioReason::Untraced {
                        package: package.clone(),
                    });
                }
            }
            if !reasons.is_empty() {
                selected.insert(scenario.path.clone(), reasons.into_iter().collect());
            }
        }
        Ok(selected)
    }
}

/// Lines added on their own that hold no code. Outside a definition, such
/// lines change nothing a test can observe.
fn is_blank_or_comment(changed: &ChangedLine) -> bool {
    let Some(text) = &changed.text else {
        return false;
    };
    let holds_no_code = |line: &str| line.trim().is_empty() || line.trim().starts_with("//");
    changed.addition_only && text.lines().all(holds_no_code)
}

impl TestPlan {
    /// Cargo applies target flags to all named packages, so only restrict a
    /// single package that needs no other test executables.
    pub fn integration_arguments(&self) -> Vec<String> {
        if self.crates.len() == 1
            && self.uncovered.is_empty()
            && let Some(plan) = self.crates.values().next()
            && let Selection::Targets { integration, tests } = &plan.selection
            && tests.is_empty()
        {
            return integration
                .iter()
                .flat_map(|name| ["--test".into(), name.clone()])
                .collect();
        }
        Vec::new()
    }

    /// Plans at crate resolution: a changed crate and every workspace crate
    /// that depends on it run all their tests.
    pub fn for_changes(
        changes: &ChangeSet,
        graph: &WorkspaceGraph,
    ) -> Result<Self, WorkspaceError> {
        Planner::new(graph).plan(changes)
    }

    /// Whether the plan runs `test` of `package`. The crate name may be
    /// written with `_` for `-`, as cargo names test binaries.
    pub fn selects(&self, package: &str, test: &str) -> bool {
        let (package, binary) = package
            .split_once("::")
            .map_or((package, None), |(p, b)| (p, Some(b)));
        let same_crate = |name: &str| name.replace('-', "_") == package.replace('-', "_");
        self.crates
            .iter()
            .find(|(name, _)| same_crate(name.as_str()))
            .is_some_and(|(_, plan)| {
                plan.selection
                    .names()
                    .is_none_or(|names| names.iter().any(|name| name.as_str() == test))
                    || plan
                        .selection
                        .integration()
                        .any(|target| Some(target) == binary)
            })
    }

    /// Keeps the crates in `crates` and the scenarios `keep_scenario`
    /// accepts, and drops the rest. For a caller that tests one deployable:
    /// the tests of a crate it is not built from say nothing about it.
    pub fn restrict_to(
        &mut self,
        crates: &BTreeSet<PackageName>,
        keep_scenario: impl Fn(&RepoPath) -> bool,
    ) {
        self.crates.retain(|package, _| crates.contains(package));
        self.scenarios.retain(|scenario, _| keep_scenario(scenario));
        for diagnostic in &mut self.scenario_diagnostics {
            diagnostic.scenarios.retain(&keep_scenario);
        }
        self.scenario_diagnostics
            .retain(|diagnostic| !diagnostic.scenarios.is_empty());
        ScenarioDiagnostic::sort(&mut self.scenario_diagnostics);
    }

    /// The selection as arguments for `cargo test`, one list per invocation,
    /// for workspaces that do not use nextest:
    ///
    /// - the crates that run all their tests, as `--package` arguments;
    /// - the crates that run some, followed by `-- --exact` and the names.
    ///
    /// The second invocation gives every name to every crate in it, so a
    /// test runs in a crate that did not select it when another crate
    /// selected a test of the same name. That runs more, never less.
    ///
    /// A crate that needs features to build what it was selected for adds
    /// `--features <crate>/<feature>` to its invocation.
    ///
    /// The caller's own arguments go before these: the list may end with the
    /// arguments of the test binary.
    pub fn cargo_test_arguments(&self) -> Vec<Vec<String>> {
        let packages = |all: bool| -> Vec<String> {
            let crates: BTreeMap<&PackageName, &CratePlan> = self
                .crates
                .iter()
                .filter(|(_, plan)| match plan.selection.names() {
                    None => all,
                    Some(names) => !all && !names.is_empty(),
                })
                .collect();
            let mut arguments: Vec<String> = crates
                .keys()
                .flat_map(|package| ["--package".to_owned(), package.to_string()])
                .collect();
            let features = Self::qualified_features(crates);
            if !features.is_empty() {
                arguments.extend(["--features".to_owned(), features.join(",")]);
            }
            arguments
        };
        let mut invocations = Vec::new();
        let whole = packages(true);
        if !whole.is_empty() {
            invocations.push(whole);
        }
        for (package, plan) in &self.crates {
            for target in plan.selection.integration() {
                let mut args = vec![
                    "--package".into(),
                    package.to_string(),
                    "--test".into(),
                    target.into(),
                ];
                let features = Self::qualified_features([(package, plan)]);
                if !features.is_empty() {
                    args.extend(["--features".into(), features.join(",")]);
                }
                invocations.push(args);
            }
        }
        let mut some = packages(false);
        if !some.is_empty() {
            let names: BTreeSet<&str> = self
                .crates
                .values()
                .filter_map(|plan| plan.selection.names())
                .flatten()
                .map(TestName::as_str)
                .collect();
            some.extend(["--".to_owned(), "--exact".to_owned()]);
            some.extend(names.into_iter().map(str::to_owned));
            invocations.push(some);
        }
        invocations
    }

    /// The features every selected crate needs, as `<crate>/<feature>`: the
    /// form `--features` takes when several crates are built at once.
    pub fn features(&self) -> Vec<String> {
        Self::qualified_features(&self.crates)
    }

    fn qualified_features<'p>(
        crates: impl IntoIterator<Item = (&'p PackageName, &'p CratePlan)>,
    ) -> Vec<String> {
        crates
            .into_iter()
            .flat_map(|(package, plan)| {
                plan.features
                    .iter()
                    .map(move |feature| format!("{package}/{feature}"))
            })
            .collect()
    }

    /// The nextest filterset that runs the selection of one crate.
    pub fn crate_filterset(package: &PackageName, plan: &CratePlan) -> String {
        let Some(names) = plan.selection.names() else {
            return format!("package(={package})");
        };
        let tests: Vec<String> = names
            .iter()
            .map(|name| format!("test(={name})"))
            .chain(
                plan.selection
                    .integration()
                    .map(|name| format!("(kind(test) & binary(={name}))")),
            )
            .collect();
        format!("(package(={package}) & ({}))", tests.join(" | "))
    }

    /// The plan as GitHub Actions step outputs, so that one job can plan and
    /// every later job can read what it needs from `needs.<job>.outputs`:
    ///
    /// - `any`: `true` when a test, scenario, or verification check is selected.
    /// - `packages`: the selected crates, as a JSON array.
    /// - `filtersets`: crate -> the nextest filterset for that crate.
    /// - `filterset`: one filterset for everything; empty when no test is
    ///   selected.
    /// - `features`: the features the selected crates need, as a JSON array
    ///   of `<crate>/<feature>`; pass them to `--features`.
    /// - `matrix`: `{"include":[{"package":…,"filterset":…,"features":[…]}]}`
    ///   for `strategy.matrix`.
    /// - `scenarios`: the selected scenario files, as a JSON array.
    /// - `checks`: the selected verification check IDs, as a JSON array.
    /// - `uncovered`: changed files no rule covers, as a JSON array.
    ///
    /// Each value is on one line.
    pub fn github_outputs(&self) -> Vec<(&'static str, String)> {
        let filtersets: BTreeMap<&PackageName, String> = self
            .crates
            .iter()
            .map(|(package, plan)| (package, Self::crate_filterset(package, plan)))
            .collect();
        let include = self.matrix_include();
        let checks: Vec<_> = self
            .checks
            .iter()
            .filter(|(_, check)| check.selected)
            .map(|(id, _)| id)
            .collect();
        let json = |value: serde_json::Value| value.to_string();
        vec![
            (
                "any",
                (!self.crates.is_empty() || !self.scenarios.is_empty() || !checks.is_empty())
                    .to_string(),
            ),
            (
                "packages",
                json(serde_json::json!(self.crates.keys().collect::<Vec<_>>())),
            ),
            ("filtersets", json(serde_json::json!(filtersets))),
            ("filterset", self.nextest_filterset().unwrap_or_default()),
            ("features", json(serde_json::json!(self.features()))),
            ("matrix", json(serde_json::json!({ "include": include }))),
            (
                "scenarios",
                json(serde_json::json!(self.scenarios.keys().collect::<Vec<_>>())),
            ),
            ("checks", json(serde_json::json!(checks))),
            ("uncovered", json(serde_json::json!(self.uncovered))),
        ]
    }

    /// One GitHub Actions matrix entry per selected crate: its name, its
    /// nextest filterset and the features it needs as `<crate>/<feature>`.
    pub fn matrix_include(&self) -> Vec<serde_json::Value> {
        self.crates
            .iter()
            .map(|(package, plan)| {
                serde_json::json!({
                    "package": package,
                    "filterset": Self::crate_filterset(package, plan),
                    "features": Self::qualified_features([(package, plan)]),
                })
            })
            .collect()
    }

    /// A nextest filterset that runs exactly the selected tests, or `None`
    /// when no test is selected.
    pub fn nextest_filterset(&self) -> Option<String> {
        if self.crates.is_empty() {
            return None;
        }
        let terms: Vec<String> = self
            .crates
            .iter()
            .map(|(package, plan)| Self::crate_filterset(package, plan))
            .collect();
        Some(terms.join(" + "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crate_plan(selection: Selection, features: &[&str]) -> CratePlan {
        CratePlan {
            selection,
            reasons: Vec::new(),
            traced_tests: BTreeSet::new(),
            test_paths: BTreeMap::new(),
            features: features
                .iter()
                .map(|feature| (*feature).to_owned())
                .collect(),
        }
    }

    fn name(raw: &str) -> PackageName {
        serde_json::from_value(serde_json::json!(raw)).expect("a package name")
    }

    fn some_tests() -> Selection {
        let test: TestName = serde_json::from_value(serde_json::json!("t")).expect("a test name");
        Selection::Tests(BTreeSet::from([test]))
    }

    #[test]
    fn each_invocation_turns_on_the_features_of_its_own_crates() {
        let plan = TestPlan {
            crates: BTreeMap::from([
                (name("a"), crate_plan(Selection::All, &["x", "y"])),
                (name("b"), crate_plan(Selection::All, &[])),
                (name("c"), crate_plan(some_tests(), &["z"])),
            ]),
            ..TestPlan::default()
        };

        assert_eq!(
            plan.cargo_test_arguments(),
            [
                vec!["--package", "a", "--package", "b", "--features", "a/x,a/y"],
                vec!["--package", "c", "--features", "c/z", "--", "--exact", "t"],
            ]
        );
        assert_eq!(plan.features(), ["a/x", "a/y", "c/z"]);
    }

    #[test]
    fn a_plan_saved_before_features_existed_still_reads() {
        let json = r#"{
            "crates": {"a": {"selection": "all", "reasons": [
                {"reason": "depends_on_external", "name": "e", "version": "1.0.0"}
            ]}},
            "scenarios": {},
            "uncovered": []
        }"#;
        let plan: TestPlan = serde_json::from_str(json).expect("reads");

        let crate_plan = &plan.crates[&name("a")];
        assert!(crate_plan.features.is_empty());
        assert_eq!(
            crate_plan.reasons,
            [Reason::DependsOnExternal {
                name: "e".into(),
                version: "1.0.0".into(),
                features: Vec::new(),
            }]
        );
        assert_eq!(plan.cargo_test_arguments(), [["--package", "a"]]);
    }
}
