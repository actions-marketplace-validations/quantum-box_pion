//! Declared specifications and externally recorded results. A declaration
//! or a selected job is never displayed as a successful verification.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use camino::Utf8Path;
use pion::checks::{self, Declaration, Input, InputKind, Manifest};
use pion::symbols::insights::Insights;
use pion::{RepoPath, git};
use serde::{Deserialize, Serialize};

use crate::cli::Failure;

#[derive(Debug, Serialize)]
pub struct Job {
    pub id: String,
    pub invariant: Option<String>,
    pub inputs: Vec<Declared>,
    pub result: Option<Recorded>,
    #[serde(skip)]
    pub build_files: BuildFiles,
}

// Keep file evidence per job. A resolved input can be a directory, while
// moving a build file requires a single, nonempty file on each side.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildFiles {
    pub paths: BTreeSet<RepoPath>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub moves: BTreeMap<RepoPath, RepoPath>,
}

impl BuildFiles {
    fn collect(
        repository: &Utf8Path,
        inputs: &[Declared],
        mut moves: BTreeMap<RepoPath, RepoPath>,
    ) -> Self {
        let paths: BTreeSet<_> = inputs
            .iter()
            .filter(|d| d.available && d.input.kind == InputKind::Build)
            .map(|d| &d.input.path)
            .filter(|p| {
                repository
                    .join(p.as_path())
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() > 0)
            })
            .cloned()
            .collect();
        moves.retain(|old, new| {
            let source = repository.join(old.as_path());
            paths.contains(new)
                && matches!(source.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        });
        Self { paths, moves }
    }
}

#[derive(Debug, Serialize)]
pub struct Declared {
    #[serde(flatten)]
    pub input: Input,
    pub available: bool,
    pub functions: Vec<usize>,
}

#[derive(Debug, Serialize)]
pub struct Recorded {
    pub revision: String,
    pub outcome: Outcome,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Results {
    revision: String,
    checks: BTreeMap<String, Outcome>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Passed,
    Failed,
    Inconclusive,
    Skipped,
}

pub fn load(
    root: &Utf8Path,
    graph: &Insights,
    path: &Utf8Path,
    results: Option<&Utf8Path>,
) -> Result<Vec<Job>, Failure> {
    let manifest =
        Manifest::parse(&fs::read_to_string(path)?).map_err(|e| format!("{path}: {e}"))?;
    let jobs = manifest.declarations();
    let recorded = if let Some(path) = results {
        let report: Results =
            serde_json::from_slice(&fs::read(path)?).map_err(|e| format!("{path}: {e}"))?;
        if report.revision.trim().is_empty() {
            return Err(format!("{path}: missing result revision").into());
        }
        for id in report.checks.keys() {
            if !jobs.contains_key(id) {
                return Err(format!("{path}: undeclared verification job {id}").into());
            }
        }
        Some(report)
    } else {
        None
    };
    link(root, graph, jobs, recorded)
}

fn link(
    root: &Utf8Path,
    graph: &Insights,
    jobs: BTreeMap<String, Declaration>,
    results: Option<Results>,
) -> Result<Vec<Job>, Failure> {
    let repository = git::repository_root(root)?.canonicalize_utf8()?;
    let prefix = root.strip_prefix(&repository)?;
    let paths: BTreeSet<_> = jobs
        .values()
        .flat_map(|job| job.inputs.iter().map(|i| &i.path))
        .collect();
    let mut available = git::tracked_inputs(&repository, None, &paths)?;
    available.retain(|p| checks::available_in_checkout(&repository, p));
    let mut defs = BTreeMap::<_, Vec<_>>::new();
    for &id in &graph.functions {
        let node = &graph.symbols[id];
        let site = node.site.as_ref().unwrap();
        let path = RepoPath::parse(prefix.join(site.path.as_path()).as_str())?;
        defs.entry(path).or_default().push((id, &node.name));
    }
    let mut linked = Vec::new();
    for (id, job) in jobs {
        let mut inputs = Vec::new();
        for input in job.inputs {
            let mut functions = Vec::new();
            if input.kind == InputKind::Implementation {
                for (file, names) in &defs {
                    if checks::covers(&input.path, file) {
                        functions.extend(
                            names
                                .iter()
                                .filter(|(_, name)| {
                                    input.symbol.as_ref().is_none_or(|s| {
                                        s.trim_end_matches("()") == name.trim_end_matches("()")
                                    })
                                })
                                .map(|(i, _)| i),
                        );
                    }
                }
                // A named invariant must point to just one definition.
                if input.symbol.is_some() && functions.len() != 1 {
                    functions.clear();
                }
            }
            inputs.push(Declared {
                available: available.contains(&input.path),
                input,
                functions,
            });
        }
        let result = results.as_ref().and_then(|r| {
            Some(Recorded {
                revision: r.revision.clone(),
                outcome: *r.checks.get(&id)?,
            })
        });
        linked.push(Job {
            build_files: BuildFiles::collect(&repository, &inputs, job.build_moves),
            id,
            invariant: job.invariant,
            inputs,
            result,
        });
    }
    Ok(linked)
}
