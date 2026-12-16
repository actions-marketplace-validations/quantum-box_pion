use super::{
    priority::{self, Priority},
    targets,
};
use crate::cli::Failure;
use camino::{Utf8Path, Utf8PathBuf};
use clap::ValueEnum;
use pion::{ChangeSet, PackageName, ReferenceGraph, Selection, TestPlan, WorkspaceGraph, git};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(clap::Args)]
pub struct Options {
    /// Run the plan against the working tree. Without this, print the plan only.
    #[arg(long, conflicts_with = "head")]
    pub(super) execute: bool,
    /// Trusted executable for each external job. Receives "check ID" or "scenario PATH".
    #[arg(long, value_name = "PROGRAM")]
    pub(super) runner: Option<Utf8PathBuf>,
    /// Directory of trusted local passes. Requires explicit context for inputs outside Git.
    #[arg(long,value_name="DIR",requires_all=["context","execute"])]
    pub(super) reuse_dir: Option<Utf8PathBuf>,
    /// Change this when ignored/generated inputs, tool configuration or test environment changes
    #[arg(long, value_name = "ID", requires = "reuse_dir")]
    pub(super) context: Option<String>,
    /// Also run all workspace tests without result reuse and report missed failures
    #[arg(long, requires = "execute")]
    pub(super) audit_full: bool,
    /// Stop after the first failed job, still running a requested full audit
    #[arg(long, requires = "execute")]
    pub(super) fail_fast: bool,
    /// Order selected test jobs by shared references with changed definitions. Requires --refs or --scip
    #[arg(long)]
    prioritize_similar: bool,
    /// Limit this run to named stages (repeatable or comma-separated). Other jobs stay visible as deferred.
    #[arg(long = "stage", value_enum, value_delimiter = ',')]
    stages: Vec<Stage>,
    /// Maximum seconds per command
    #[arg(long,default_value_t=600,value_parser=clap::value_parser!(u64).range(1..=86400))]
    pub(super) timeout: u64,
    #[arg(long,value_enum,default_value_t=Format::Text)]
    pub(super) format: Format,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Stage {
    Check,
    Test,
    Clippy,
    External,
}

impl Options {
    pub fn validate(&self) -> Result<(), Failure> {
        if self.audit_full && !self.stages.is_empty() && !self.stages.contains(&Stage::Test) {
            return Err("--audit-full requires the test stage".into());
        }
        Ok(())
    }
    fn requested(&self, job: &Job) -> bool {
        let stage = match job.kind {
            Kind::Audit => return true,
            Kind::Check => Stage::Check,
            Kind::Test => Stage::Test,
            Kind::Clippy => Stage::Clippy,
            Kind::Verification | Kind::Scenario => Stage::External,
        };
        self.stages.is_empty() || self.stages.contains(&stage)
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Format {
    Text,
    Json,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    Test,
    Check,
    Clippy,
    Scenario,
    Verification,
    Audit,
}

#[derive(Debug, Serialize, Clone)]
pub(super) struct Job {
    pub(super) kind: Kind,
    pub(super) program: Option<Utf8PathBuf>,
    pub(super) arguments: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) expected: Vec<String>,
    /// Expected observations in known executables, including after a retry.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) witnesses: BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) priority: Option<Priority>,
}

impl Job {
    fn select(&mut self, names: Vec<String>) {
        self.arguments.extend(["--".into(), "--exact".into()]);
        self.arguments.extend(names.iter().cloned());
        self.expected = names;
    }

    fn cargo(
        kind: Kind,
        manifest: &Utf8Path,
        packages: impl IntoIterator<Item = PackageName>,
        features: &[String],
    ) -> Self {
        let task = match kind {
            Kind::Check => "check",
            Kind::Clippy => "clippy",
            _ => "test",
        };
        let mut args = vec![
            task.to_owned(),
            "--manifest-path".to_owned(),
            manifest.to_string(),
            "--locked".into(),
            "--color".into(),
            "never".into(),
        ];
        if matches!(kind, Kind::Check | Kind::Clippy) {
            args.push("--all-targets".into());
        } else {
            args.push("--no-fail-fast".into());
        }
        for name in packages {
            args.extend(["--package".into(), name.to_string()]);
        }
        if !features.is_empty() {
            args.extend(["--features".into(), features.join(",")]);
        }
        if kind == Kind::Clippy {
            args.extend(["--".into(), "-D".into(), "warnings".into()]);
        }
        Self {
            kind,
            program: Some("cargo".into()),
            arguments: args,
            expected: vec![],
            witnesses: BTreeSet::new(),
            priority: None,
        }
    }

    pub(super) fn display(&self) -> String {
        let mut fields = vec![self.program.as_deref().map_or("<runner>", |p| p.as_str())];
        fields.extend(self.arguments.iter().map(String::as_str));
        fields
            .into_iter()
            .map(|a| {
                if a.chars()
                    .all(|c| c.is_alphanumeric() || "-_/.:=,".contains(c))
                {
                    a.to_string()
                } else {
                    format!("{a:?}")
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Serialize)]
pub struct Schedule {
    #[serde(skip)]
    pub(super) root: Utf8PathBuf,
    pub(super) changes: ChangeSet,
    pub plan: TestPlan,
    pub(super) build_packages: BTreeSet<PackageName>,
    pub(super) workspace_fallback: bool,
    pub(super) jobs: Vec<Job>,
    pub(super) deferred: Vec<Job>,
}

impl Schedule {
    pub fn new(
        manifest: &Utf8Path,
        graph: &WorkspaceGraph,
        symbols: Option<&ReferenceGraph>,
        build: TestPlan,
        changes: ChangeSet,
        plan: TestPlan,
        options: &Options,
    ) -> Result<Self, Failure> {
        let manifest = manifest.canonicalize_utf8()?;
        let root = git::repository_root(graph.workspace_root())?.canonicalize_utf8()?;
        let workspace_fallback = !plan.uncovered.is_empty();
        let build_packages: BTreeSet<_> = if workspace_fallback {
            graph.packages()
        } else {
            build
                .crates
                .keys()
                .chain(plan.crates.keys())
                .cloned()
                .collect()
        };
        let features: Vec<_> = build
            .features()
            .into_iter()
            .chain(plan.features())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if options.prioritize_similar && symbols.is_none() {
            return Err("--prioritize-similar requires --scip or --refs".into());
        }
        let mut jobs = cargo_jobs(
            &manifest,
            graph,
            symbols,
            &plan,
            &build_packages,
            &features,
            options,
        );
        add_external(&mut jobs, &plan, options);
        if options.audit_full {
            let mut audit = Job::cargo(Kind::Audit, &manifest, [], &features);
            audit.arguments.push("--workspace".into());
            jobs.push(audit);
        }
        let (jobs, deferred) = jobs.into_iter().partition(|j| options.requested(j));
        Ok(Self {
            root,
            changes,
            plan,
            build_packages,
            workspace_fallback,
            jobs,
            deferred,
        })
    }
}

fn cargo_jobs(
    manifest: &Utf8Path,
    graph: &WorkspaceGraph,
    symbols: Option<&ReferenceGraph>,
    plan: &TestPlan,
    build_packages: &BTreeSet<PackageName>,
    features: &[String],
    options: &Options,
) -> Vec<Job> {
    let mut jobs = vec![];
    if !build_packages.is_empty() {
        jobs.push(Job::cargo(
            Kind::Check,
            manifest,
            build_packages.iter().cloned(),
            features,
        ));
    }
    if !plan.uncovered.is_empty() {
        let mut all = Job::cargo(Kind::Test, manifest, [], features);
        all.arguments.push("--workspace".into());
        jobs.push(all);
    } else {
        jobs.extend(test_jobs(manifest, graph, symbols, plan, options));
    }
    if !build_packages.is_empty() {
        jobs.push(Job::cargo(
            Kind::Clippy,
            manifest,
            build_packages.iter().cloned(),
            features,
        ));
    }
    jobs
}

fn add_external(jobs: &mut Vec<Job>, plan: &TestPlan, options: &Options) {
    for path in plan.scenarios.keys() {
        jobs.push(Job {
            kind: Kind::Scenario,
            program: options.runner.clone(),
            arguments: vec!["scenario".into(), path.to_string()],
            expected: vec![],
            witnesses: BTreeSet::new(),
            priority: None,
        });
    }
    for (id, decision) in &plan.checks {
        if decision.selected {
            jobs.push(Job {
                kind: Kind::Verification,
                program: options.runner.clone(),
                arguments: vec!["check".into(), id.clone()],
                expected: vec![],
                witnesses: BTreeSet::new(),
                priority: None,
            });
        }
    }
}

fn test_jobs(
    manifest: &Utf8Path,
    graph: &WorkspaceGraph,
    symbols: Option<&ReferenceGraph>,
    plan: &TestPlan,
    options: &Options,
) -> Vec<Job> {
    let mut narrow = vec![];
    let mut libraries = Libraries::default();
    let mut all = BTreeMap::new();
    let targets = if plan
        .crates
        .values()
        .any(|c| matches!(c.selection, Selection::Tests(_)))
    {
        targets::resolve(graph, symbols)
    } else {
        BTreeMap::new()
    };
    let priorities = symbols
        .filter(|_| options.prioritize_similar)
        .map(|graph| priority::rank(graph, plan))
        .unwrap_or_default();
    for (name, c) in &plan.crates {
        let Selection::Tests(tests) = &c.selection else {
            all.insert(name.clone(), c.clone());
            continue;
        };
        let filters = targets::filters(&targets, name, tests);
        let names: Vec<String> = tests.iter().map(ToString::to_string).collect();
        if !options.fail_fast && c.features.is_empty() && libraries.add(name, &filters, &names) {
            libraries.priority =
                Priority::strongest(libraries.priority.take(), priorities.get(name));
            continue;
        }
        let mut job = Job::cargo(
            Kind::Test,
            manifest,
            [name.clone()],
            &c.features
                .iter()
                .map(|f| format!("{name}/{f}"))
                .collect::<Vec<_>>(),
        );
        job.priority = priorities.get(name).cloned();
        job.witnesses = filters.witnesses;
        job.arguments.extend(filters.flags);
        job.select(names);
        narrow.push(job);
    }
    narrow.extend(libraries.job(manifest));
    narrow.sort_by(|a, b| {
        Priority::compare(&b.priority, &a.priority)
            .then_with(|| a.expected.len().cmp(&b.expected.len()))
    });
    if !all.is_empty() {
        let broad = TestPlan {
            crates: all,
            ..Default::default()
        };
        narrow.push(Job::cargo(
            Kind::Test,
            manifest,
            broad.crates.keys().cloned(),
            &broad.features(),
        ));
    }
    narrow
}

/// Rust's test harness accepts a union of exact names. Run compatible
/// libraries together to share dependency compilation and Cargo startup.
/// Keep distinct features, colliding binary names and fail-fast jobs separate.
#[derive(Default)]
struct Libraries {
    packages: Vec<PackageName>,
    binaries: BTreeSet<String>,
    names: BTreeSet<String>,
    witnesses: BTreeSet<String>,
    priority: Option<Priority>,
}
impl Libraries {
    fn add(&mut self, package: &PackageName, filters: &targets::Filters, names: &[String]) -> bool {
        let Some(binary) = &filters.library else {
            return false;
        };
        if !self.binaries.insert(binary.to_owned()) {
            return false;
        }
        self.packages.push(package.clone());
        self.names.extend(names.iter().cloned());
        self.witnesses.extend(filters.witnesses.iter().cloned());
        true
    }
    fn job(self, manifest: &Utf8Path) -> Option<Job> {
        if self.packages.is_empty() {
            return None;
        }
        let mut job = Job::cargo(Kind::Test, manifest, self.packages, &[]);
        job.arguments.push("--lib".into());
        job.witnesses = self.witnesses;
        job.priority = self.priority;
        job.select(self.names.into_iter().collect());
        Some(job)
    }
}
