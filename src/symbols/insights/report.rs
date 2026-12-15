//! Data shared by the CLI, the offline map and the analysis passes.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::scenario::ScenarioDiagnostic;
use crate::{PackageName, RepoPath};

#[derive(Debug, Serialize)]
pub struct Insights {
    pub files: Vec<File>,
    pub cycles: Vec<Cycle>,
    /// Paths share their tails. Each next hop indexes this array, so even a
    /// long chain of functions takes linear space in a saved report.
    pub symbols: Vec<Symbol>,
    /// Indices of uniquely located functions and methods, excluding tests,
    /// ordered by the number of distinct immediate dependents.
    pub functions: Vec<usize>,
    pub tests: usize,
    pub scenarios: usize,
    pub untraced_scenarios: usize,
    pub scenario_diagnostics: Vec<ScenarioDiagnostic>,
    /// Indexed identities with conflicting source locations, omitted from paths.
    pub ambiguous_symbols: Vec<AmbiguousSymbol>,
    pub unrecorded: BTreeSet<PackageName>,
    pub history: Option<History>,
}

#[derive(Debug, Serialize)]
pub struct AmbiguousSymbol {
    pub name: String,
    pub sites: Vec<Site>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct File {
    pub path: RepoPath,
    pub incoming: usize,
    /// One use and definition per outgoing file, sorted by definition path.
    pub dependencies: Vec<Edge>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<usize>,
}

impl File {
    pub(super) fn depends_on(&self, path: &RepoPath) -> bool {
        self.dependencies
            .binary_search_by(|edge| edge.definition.path.cmp(path))
            .is_ok()
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Cycle {
    /// One strongly connected component, with one closed example path.
    pub files: Vec<RepoPath>,
    pub example: Vec<Edge>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edge {
    pub reference: Site,
    pub definition: Site,
    pub symbol: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    pub path: RepoPath,
    /// One-based line. Compiler records point to the start of the item.
    pub line: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Symbol {
    pub name: String,
    pub site: Option<Site>,
    /// Indices of distinct definitions affected by this definition.
    pub dependents: Vec<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scenario: Option<RepoPath>,
    /// Every scenario registered to this handler, for on-demand impact lists.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scenarios: Vec<RepoPath>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_test: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_scenario: Option<usize>,
}

impl Symbol {
    pub fn has_check_path(&self) -> bool {
        self.test.is_some()
            || self.scenario.is_some()
            || self.next_test.is_some()
            || self.next_scenario.is_some()
    }
}

#[derive(Debug, Serialize)]
pub struct History {
    pub inspected: usize,
    pub excluded: usize,
    pub max_files: usize,
    pub min_shared: usize,
    pub pairs: Vec<Pair>,
}

#[derive(Debug, Serialize)]
pub struct Pair {
    pub left: RepoPath,
    pub right: RepoPath,
    pub shared: usize,
    pub left_changes: usize,
    pub right_changes: usize,
    /// Share of commits touching either file that touched both (Jaccard).
    pub percent: usize,
    pub direct_reference: bool,
    pub examples: Vec<String>,
}
