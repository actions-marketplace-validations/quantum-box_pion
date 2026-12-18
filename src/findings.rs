//! Rank production files by four review questions. Each threshold is the
//! 95th percentile within the workspace, with a floor so that a small
//! workspace does not flag ordinary files. The page words the findings.
use std::collections::BTreeMap;

use serde::Serialize;

use crate::design::Module;

/// Share of production files at or above each threshold.
const PERCENTILE: f64 = 0.95;
/// Lower bounds for the percentiles.
const FLOOR: Thresholds = Thresholds {
    complexity: 30,
    changes: 3,
    impact: 10,
    incoming: 5,
};
/// Untested functions that make a widely used file a finding.
const UNTESTED: usize = 3;
/// Share of outgoing among all file references for a cascading file.
const INSTABILITY_PERCENT: usize = 30;
/// A file needs this many functions before its cohesion is judged.
const SCATTERED_FUNCTIONS: usize = 15;
const SCATTERED_COHESION: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Many files reach it and some of its functions have no test.
    Unguarded,
    /// Edited often and branches a lot.
    ChangedAndComplex,
    /// Widely used while it also depends on many files.
    Cascading,
    /// Many functions that do not depend on one another. Advisory: a
    /// repository of independent queries looks the same.
    Scattered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Thresholds {
    pub complexity: usize,
    pub changes: usize,
    pub impact: usize,
    pub incoming: usize,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Finding {
    pub kind: Kind,
    pub path: String,
    /// Orders findings of one kind. Larger is more urgent.
    pub score: usize,
}

#[derive(Debug, Serialize)]
pub struct Findings {
    /// Production files that were judged.
    pub files: usize,
    /// Test files left out of every threshold and finding.
    pub tests: usize,
    /// Whether Git history was read. Without it no file is "changed often".
    pub history: bool,
    pub thresholds: Thresholds,
    pub items: Vec<Finding>,
}

/// Test helpers, fixtures and examples do not ship, and their many
/// independent stubs would otherwise dominate the rankings.
pub fn is_test_path(path: &str) -> bool {
    let (dirs, file) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = file.strip_suffix(".rs").unwrap_or(file);
    dirs.split('/').any(|dir| {
        matches!(
            dir,
            "tests" | "test" | "benches" | "examples" | "fixtures" | "test_support"
        )
    }) || matches!(
        stem,
        "tests" | "test" | "test_support" | "stubs" | "fixtures"
    ) || stem.ends_with("_tests")
        || stem.ends_with("_test")
}

fn percentile(mut values: Vec<usize>, floor: usize) -> usize {
    values.sort_unstable();
    let index = (values.len() as f64 * PERCENTILE) as usize;
    values
        .get(index.min(values.len().saturating_sub(1)))
        .copied()
        .unwrap_or_default()
        .max(floor)
}

fn thresholds(modules: &[&Module], changes: &BTreeMap<&str, usize>) -> Thresholds {
    let column = |f: fn(&Module) -> usize| modules.iter().map(|m| f(m)).collect();
    let edits = modules
        .iter()
        .map(|m| changes.get(m.path.as_str()).copied().unwrap_or_default())
        .collect();
    Thresholds {
        complexity: percentile(column(|m| m.complexity), FLOOR.complexity),
        changes: percentile(edits, FLOOR.changes),
        impact: percentile(column(|m| m.impact), FLOOR.impact),
        incoming: percentile(column(|m| m.incoming), FLOOR.incoming),
    }
}

/// The findings for one file, most urgent kind first.
fn judge(m: &Module, edits: usize, t: &Thresholds) -> Vec<(Kind, usize)> {
    let functions: usize = m.components.iter().map(Vec::len).sum();
    let references = m.incoming + m.outgoing;
    let mut found = Vec::new();
    if m.impact >= t.impact && m.untested >= UNTESTED {
        found.push((Kind::Unguarded, m.impact * m.untested));
    }
    if m.complexity >= t.complexity && edits >= t.changes {
        found.push((Kind::ChangedAndComplex, m.complexity * edits));
    }
    if m.incoming >= t.incoming && 100 * m.outgoing >= INSTABILITY_PERCENT * references {
        found.push((Kind::Cascading, m.incoming * m.outgoing));
    }
    if functions >= SCATTERED_FUNCTIONS
        && m.cohesion_percent.is_some_and(|c| c < SCATTERED_COHESION)
    {
        found.push((Kind::Scattered, functions));
    }
    found
}

/// `changes` maps a file to its commits in the inspected history, if any.
pub fn find(modules: &[Module], changes: Option<&BTreeMap<&str, usize>>) -> Findings {
    let (tests, production): (Vec<_>, Vec<_>) = modules.iter().partition(|m| is_test_path(&m.path));
    let empty = BTreeMap::new();
    let edits = changes.unwrap_or(&empty);
    let thresholds = thresholds(&production, edits);
    let mut items: Vec<_> = production
        .iter()
        .flat_map(|m| {
            let count = edits.get(m.path.as_str()).copied().unwrap_or_default();
            judge(m, count, &thresholds)
                .into_iter()
                .map(|(kind, score)| Finding {
                    kind,
                    path: m.path.clone(),
                    score,
                })
        })
        .collect();
    items.sort_by(|a, b| (a.kind, b.score, &a.path).cmp(&(b.kind, a.score, &b.path)));
    Findings {
        files: production.len(),
        tests: tests.len(),
        history: changes.is_some(),
        thresholds,
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(path: &str) -> Module {
        Module {
            path: path.to_owned(),
            components: vec![vec![1, 2]],
            cohesion_percent: Some(100),
            ..Module::default()
        }
    }

    #[test]
    fn recognises_test_files() {
        for path in [
            "core/tests/api.rs",
            "core/src/tests.rs",
            "core/src/app/tests/stubs.rs",
            "core/src/cart_selection_tests.rs",
            "core/src/test_support.rs",
            "core/benches/speed.rs",
        ] {
            assert!(is_test_path(path), "{path}");
        }
        for path in [
            "core/src/testing_clock.rs",
            "core/src/contest.rs",
            "src/lib.rs",
        ] {
            assert!(!is_test_path(path), "{path}");
        }
    }

    #[test]
    fn floors_keep_a_small_workspace_quiet() {
        let mut busy = module("src/busy.rs");
        busy.complexity = 20;
        let changes = BTreeMap::from([("src/busy.rs", 2)]);
        let found = find(&[busy, module("src/idle.rs")], Some(&changes));
        assert_eq!(found.thresholds, FLOOR);
        assert!(found.items.is_empty());
    }

    #[test]
    fn reports_each_question_and_skips_tests() {
        let mut hot = module("src/hot.rs");
        hot.complexity = 200;
        let mut unguarded = module("src/money.rs");
        unguarded.impact = 900;
        unguarded.untested = 12;
        let mut cascading = module("src/ports.rs");
        (cascading.incoming, cascading.outgoing) = (19, 29);
        let mut scattered = module("src/queries.rs");
        scattered.components = (0..20).map(|id| vec![id]).collect();
        scattered.cohesion_percent = Some(0);
        let mut stub = scattered.clone();
        stub.path = "src/app/tests/stubs.rs".to_owned();
        let changes = BTreeMap::from([("src/hot.rs", 10)]);
        let found = find(
            &[hot, unguarded, cascading, scattered, stub],
            Some(&changes),
        );
        let kinds: Vec<_> = found
            .items
            .iter()
            .map(|f| (f.kind, f.path.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [
                (Kind::Unguarded, "src/money.rs"),
                (Kind::ChangedAndComplex, "src/hot.rs"),
                (Kind::Cascading, "src/ports.rs"),
                (Kind::Scattered, "src/queries.rs"),
            ]
        );
        assert_eq!((found.files, found.tests), (4, 1));
    }

    #[test]
    fn needs_history_to_call_a_file_changed_often() {
        let mut hot = module("src/hot.rs");
        hot.complexity = 200;
        let found = find(&[hot], None);
        assert!(!found.history);
        assert!(found.items.is_empty());
    }
}
