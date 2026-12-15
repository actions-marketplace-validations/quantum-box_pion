//! Compare adjacent saved reports by stable source identities. Local symbol
//! numbers and line numbers are not stable between index builds.
use std::collections::{BTreeMap, BTreeSet};

use camino::Utf8PathBuf;
use pion::RepoPath;
use pion::symbols::insights::{Cycle, File, Insights, Symbol};
use serde::{Deserialize, Serialize};

use crate::cli::Failure;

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
}

type Relation = [RepoPath; 2];
type Key = (RepoPath, String);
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
    pub delta: Option<Delta>,
}

#[derive(Debug, Default, Serialize)]
pub struct Delta {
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
        for (key, value) in &self.known {
            let (Some((line, now)), Some(Some((_, before)))) = (value, base.known.get(key)) else {
                continue;
            };
            delta.compared += 1;
            if before != now {
                let item = Function {
                    path: key.0.clone(),
                    name: key.1.clone(),
                    line: *line,
                };
                if *now {
                    delta.gained_tests.push(item)
                } else {
                    delta.lost_tests.push(item)
                }
            }
        }
        delta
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
            .and_then(|h| h.label)
            .unwrap_or_else(|| path.file_name().unwrap_or("Snapshot").into());
        let frame = Frame::new(
            label,
            &report.files,
            &report.cycles,
            &report.functions,
            report.tests,
            &report.symbols,
        )
        .map_err(|e| format!("{path}: {e}"))?;
        steps.push(frame.step(previous.as_ref()));
        previous = Some(frame);
    }
    let current = Frame::new(
        label.unwrap_or("Current workspace").to_owned(),
        &graph.files,
        &graph.cycles,
        &graph.functions,
        graph.tests,
        &graph.symbols,
    )?;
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
