//! Compare adjacent saved reports by stable source identities. Local symbol
//! numbers and line numbers are not stable between index builds.
use std::collections::{BTreeMap, BTreeSet};

use camino::Utf8PathBuf;
use pion::RepoPath;
use pion::symbols::insights::{Cycle, File, Insights, Symbol};
use serde::{Deserialize, Serialize};

use crate::cli::Failure;
use crate::design::{Design, Totals};
mod diff;
use diff::{Baseline, Change};

#[derive(Deserialize)]
struct Saved {
    files: Vec<File>,
    cycles: Vec<Cycle>,
    functions: Vec<usize>,
    tests: usize,
    symbols: Vec<Symbol>,
    quality: Option<Header>,
}

#[derive(Deserialize)]
struct Header {
    label: Option<String>,
    design: Option<Baseline>,
}

type Relation = [RepoPath; 2];
use diff::Key;
type Set<T> = BTreeSet<T>;

struct Frame {
    label: String,
    files: Set<RepoPath>,
    edges: Set<Relation>,
    cycles: Set<Vec<RepoPath>>,
    tests: usize,
    functions: usize,
    with_test: usize,
    // None marks conflicting names within a file. Never guess pairing.
    known: BTreeMap<Key, Option<(u32, bool)>>,
    ids: BTreeMap<Key, usize>,
    design: Option<Baseline>,
}

#[derive(Debug, Serialize)]
pub struct Step {
    pub label: String,
    pub files: usize,
    pub edges: usize,
    pub cycles: usize,
    pub tests: usize,
    pub functions: usize,
    pub with_test: usize,
    pub quality: Option<Totals>,
    pub delta: Option<Delta>,
}

#[derive(Debug, Default, Serialize)]
pub struct Delta {
    /// True only if we compared at least one pair of source-backed functions.
    pub comparable: bool,
    pub profiles_compared: usize,
    pub changes: Vec<Change>,
    pub moved: Vec<Relocation>,
    pub unmatched_before: usize,
    pub unmatched_after: usize,
    pub added_files: Vec<RepoPath>,
    pub removed_files: Vec<RepoPath>,
    pub added_edges: Vec<Relation>,
    pub removed_edges: Vec<Relation>,
    pub added_cycles: Vec<Vec<RepoPath>>,
    pub removed_cycles: Vec<Vec<RepoPath>>,
    pub compared: usize,
    pub lost_tests: Vec<Function>,
    pub gained_tests: Vec<Function>,
}

#[derive(Debug, Serialize)]
pub struct Relocation {
    pub from: Function,
    pub to: Function,
}

impl Delta {
    fn match_function(
        &mut self,
        (previous, old_line, before): (&Key, u32, bool),
        (key, line, now): (&Key, u32, bool),
    ) {
        self.compared += 1;
        let function = |k: &Key, line| Function {
            path: k.0.clone(),
            name: k.1.clone(),
            line,
        };
        if previous != key {
            self.moved.push(Relocation {
                from: function(previous, old_line),
                to: function(key, line),
            });
        }
        match (before, now) {
            (true, false) => self.lost_tests.push(function(key, line)),
            (false, true) => self.gained_tests.push(function(key, line)),
            _ => {}
        }
    }
    pub fn blocks_regression_check(&self) -> bool {
        !self.comparable
            || !self.added_cycles.is_empty()
            || !self.lost_tests.is_empty()
            || self.changes.iter().any(Change::blocks)
    }
}

#[derive(Debug, Serialize)]
pub struct Function {
    pub path: RepoPath,
    pub name: String,
    pub line: u32,
}

impl Frame {
    fn new(
        label: String,
        files: &[File],
        cycles: &[Cycle],
        functions: &[usize],
        tests: usize,
        symbols: &[Symbol],
    ) -> Result<Self, Failure> {
        let mut known = BTreeMap::new();
        let mut ids = BTreeMap::new();
        let mut with_test = 0;
        for &id in functions {
            let node = symbols
                .get(id)
                .ok_or("invalid function index in snapshot")?;
            let site = node
                .site
                .as_ref()
                .ok_or("missing function location in snapshot")?;
            if node.next_test.is_some_and(|n| n >= symbols.len()) {
                return Err("invalid test reference in snapshot".into());
            }
            let reached = node.next_test.is_some();
            ids.insert((site.path.clone(), node.name.clone()), id);
            with_test += usize::from(reached);
            known
                .entry((site.path.clone(), node.name.clone()))
                .and_modify(|v| *v = None)
                .or_insert(Some((site.line, reached)));
        }
        let edges = files
            .iter()
            .flat_map(|f| {
                f.dependencies
                    .iter()
                    .map(|e| [f.path.clone(), e.definition.path.clone()])
            })
            .collect();
        let cycles = cycles
            .iter()
            .map(|group| {
                let mut paths = group.files.clone();
                paths.sort();
                paths
            })
            .collect();
        Ok(Self {
            label,
            files: files.iter().map(|f| f.path.clone()).collect(),
            edges,
            cycles,
            tests,
            functions: functions.len(),
            with_test,
            known,
            ids,
            design: None,
        })
    }

    fn step(&self, previous: Option<&Self>) -> Step {
        Step {
            label: self.label.clone(),
            files: self.files.len(),
            edges: self.edges.len(),
            cycles: self.cycles.len(),
            functions: self.functions,
            with_test: self.with_test,
            quality: self.design.as_ref().map(|d| d.totals.clone()),
            tests: self.tests,
            delta: previous.map(|base| self.compare(base)),
        }
    }

    fn compare(&self, base: &Self) -> Delta {
        let mut delta = Delta {
            added_files: diff(&self.files, &base.files),
            removed_files: diff(&base.files, &self.files),
            added_edges: diff(&self.edges, &base.edges),
            removed_edges: diff(&base.edges, &self.edges),
            added_cycles: diff(&self.cycles, &base.cycles),
            removed_cycles: diff(&base.cycles, &self.cycles),
            ..Delta::default()
        };
        let has_design = base.design.is_some() && self.design.is_some();
        let moves = self.relocations(base);
        for (key, value) in &self.known {
            let Some((line, now)) = value else { continue };
            let before_key = moves.get(key).copied().unwrap_or(key);
            let Some(Some((old_line, before))) = base.known.get(before_key) else {
                if has_design && let Some(added) = self.profile(key) {
                    diff::added(&mut delta.changes, key, *line, added);
                }
                continue;
            };
            if let (Some(old), Some(new)) = (base.profile(before_key), self.profile(key)) {
                delta.profiles_compared += 1;
                diff::function(&mut delta.changes, key, *line, old, new);
            }
            delta.match_function((before_key, *old_line, *before), (key, *line, *now));
        }
        delta.comparable = delta.profiles_compared > 0;
        delta.unmatched_before = base.functions - delta.compared;
        delta.unmatched_after = self.functions - delta.compared;
        if let (Some(old), Some(new)) = (&base.design, &self.design) {
            diff::workspace(&mut delta.changes, old, new);
        }
        delta.changes.sort_by_key(|c| c.direction);
        delta
    }

    /// Match only if the identity is unique in each graph and neither
    /// endpoint can be paired by path and qualified name.
    fn relocations<'a>(&'a self, base: &'a Self) -> BTreeMap<&'a Key, &'a Key> {
        let previous = base.signatures();
        let mut result = BTreeMap::new();
        for (identity, current) in self.signatures() {
            let (Some(key), Some(Some(old))) = (current, previous.get(identity)) else {
                continue;
            };
            if !base.known.contains_key(key) && !self.known.contains_key(*old) {
                result.insert(key, *old);
            }
        }
        result
    }

    fn profile(&self, key: &Key) -> Option<&crate::design::Profile> {
        self.design.as_ref()?.profiles.get(self.ids.get(key)?)
    }

    fn signatures(&self) -> BTreeMap<&String, Option<&Key>> {
        let mut map = BTreeMap::new();
        let Some(design) = &self.design else {
            return map;
        };
        let unique: BTreeMap<_, _> = self
            .ids
            .iter()
            .filter(|(key, _)| self.known[*key].is_some())
            .map(|(key, id)| (*id, key))
            .collect();
        // Count every occurrence, including colliding local symbol names.
        for (id, profile) in &design.profiles {
            map.entry(&profile.identity)
                .and_modify(|value| *value = None)
                .or_insert(unique.get(id).copied());
        }
        map
    }
}

fn diff<T: Ord + Clone>(left: &Set<T>, right: &Set<T>) -> Vec<T> {
    left.difference(right).cloned().collect()
}

/// Only the two adjacent topologies need to be in memory.
pub fn compare(
    paths: &[Utf8PathBuf],
    label: Option<&str>,
    graph: &Insights,
    design: &Design,
) -> Result<Vec<Step>, Failure> {
    let mut steps = Vec::new();
    let mut previous = None;
    for path in paths {
        let report: Saved = serde_json::from_reader(std::io::BufReader::new(
            std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?,
        ))
        .map_err(|e| format!("{path}: {e}"))?;
        let label = report
            .quality
            .as_ref()
            .and_then(|h| h.label.clone())
            .unwrap_or_else(|| path.file_name().unwrap_or("Snapshot").into());
        let mut frame = Frame::new(
            label,
            &report.files,
            &report.cycles,
            &report.functions,
            report.tests,
            &report.symbols,
        )
        .map_err(|e| format!("{path}: {e}"))?;
        frame.design = report.quality.and_then(|h| h.design);
        if let Some(d) = &frame.design {
            d.validate(&report.functions)
                .map_err(|e| format!("{path}: {e}"))?;
        }
        steps.push(frame.step(previous.as_ref()));
        previous = Some(frame);
    }
    let mut current = Frame::new(
        label.unwrap_or("Current workspace").to_owned(),
        &graph.files,
        &graph.cycles,
        &graph.functions,
        graph.tests,
        &graph.symbols,
    )?;
    current.design = Some(Baseline::from(design));
    steps.push(current.step(previous.as_ref()));
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pion::symbols::insights::Site;
    fn sym(name: &str, line: u32, reached: bool) -> Symbol {
        Symbol {
            name: name.into(),
            site: Some(Site {
                path: RepoPath::parse("lib.rs").unwrap(),
                line,
            }),
            test: None,
            next_test: reached.then_some(0),
            scenario: None,
            scenarios: Vec::new(),
            next_scenario: None,
            dependents: vec![],
        }
    }
    #[test]
    fn matches_by_file_and_qualified_name_and_excludes_collisions() {
        let old = Frame::new(
            "old".into(),
            &[],
            &[],
            &[0, 1, 2],
            1,
            &[sym("a", 1, true), sym("b", 2, false), sym("c", 3, true)],
        )
        .unwrap();
        let new = Frame::new(
            "new".into(),
            &[],
            &[],
            &[0, 1, 2, 3],
            1,
            &[
                sym("b", 7, true),
                sym("c", 8, false),
                sym("a", 9, false),
                sym("c", 10, false),
            ],
        )
        .unwrap();
        let diff = new.compare(&old);
        assert_eq!(diff.compared, 2);
        assert_eq!(diff.gained_tests[0].name, "b");
        assert_eq!(diff.lost_tests.len(), 1);
        assert_eq!(diff.lost_tests[0].line, 9);
        assert!(Frame::new("bad".into(), &[], &[], &[1], 0, &[]).is_err());
    }
}
