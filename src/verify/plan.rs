use super::{
    job::{Job, Kind},
    priority::{self, Priority},
    targets, timing,
};
use crate::cli::Failure;
use camino::{Utf8Path, Utf8PathBuf};
use clap::ValueEnum;
use pion::{ChangeSet, PackageName, ReferenceGraph, TestPlan, WorkspaceGraph, git};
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
    /// Prior nextest JUnit report for ordering test jobs by cost and observed failures. Repeatable.
    #[arg(long, value_name = "JUNIT")]
    timings: Vec<Utf8PathBuf>,
    /// Run only the first N measured, individually traced test names. Keep the full schedule deferred.
    #[arg(long, requires="timings", conflicts_with_all=["stages","audit_full"], value_parser=clap::value_parser!(u32).range(1..))]
    first: Option<u32>,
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
        let targets = targets::Targets::resolve(graph, symbols, &plan, options.first.is_some());
        let mut jobs = cargo_jobs(
            &manifest,
            &targets,
            symbols,
            &plan,
            &build_packages,
            &features,
            options,
        );
        if !workspace_fallback && build_packages.len() == 1 {
            focus_build(&mut jobs, &build);
        }
        add_external(&mut jobs, &plan, options);
        if options.audit_full {
            let mut audit = Job::cargo(Kind::Audit, &manifest, [], &features);
            audit.arguments.push("--workspace".into());
            jobs.push(audit);
        }
        let (jobs, deferred) = schedule_stages(jobs, &manifest, &targets, symbols, &plan, options)?;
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

// Only restrict check and Clippy when the pre-narrowing plan establishes
// that the integration executables cover every changed input.
fn focus_build(jobs: &mut [Job], build: &TestPlan) {
    let targets = build.integration_arguments();
    if targets.is_empty() {
        return;
    }
    for job in jobs
        .iter_mut()
        .filter(|j| matches!(j.kind, Kind::Check | Kind::Clippy))
    {
        if let Some(i) = job.arguments.iter().position(|arg| arg == "--all-targets") {
            job.arguments.splice(i..=i, targets.iter().cloned());
        }
    }
}

fn schedule_stages(
    mut jobs: Vec<Job>,
    manifest: &Utf8Path,
    targets: &targets::Targets,
    symbols: Option<&ReferenceGraph>,
    plan: &TestPlan,
    options: &Options,
) -> Result<(Vec<Job>, Vec<Job>), Failure> {
    if options.prioritize_similar && symbols.is_none() {
        return Err("--prioritize-similar requires --scip or --refs".into());
    }
    let history = timing::History::read(&options.timings)?;
    history.order(&mut jobs);
    if let Some(n) = options.first {
        let quick = first_jobs(
            manifest, targets, symbols, plan, &history, n as usize, options,
        )?;
        Ok((quick, jobs))
    } else {
        Ok(jobs.into_iter().partition(|j| options.requested(j)))
    }
}

fn cargo_jobs(
    manifest: &Utf8Path,
    targets: &targets::Targets,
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
        jobs.extend(test_jobs(manifest, targets, symbols, plan, options));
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
            timing: None,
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
                timing: None,
            });
        }
    }
}

fn test_jobs(
    manifest: &Utf8Path,
    targets: &targets::Targets,
    symbols: Option<&ReferenceGraph>,
    plan: &TestPlan,
    options: &Options,
) -> Vec<Job> {
    let mut narrow = vec![];
    let mut libraries = Libraries::default();
    let mut all = BTreeMap::new();
    let priorities = symbols
        .filter(|_| options.prioritize_similar)
        .map(|graph| priority::rank(graph, plan))
        .unwrap_or_default();
    for (name, c) in &plan.crates {
        let Some(mut tests) = c.selection.names().cloned() else {
            all.insert(name.clone(), c.clone());
            continue;
        };
        let features: Vec<_> = c.features.iter().map(|f| format!("{name}/{f}")).collect();
        for target in c.selection.integration() {
            let mut job = Job::cargo(Kind::Test, manifest, [name.clone()], &features);
            job.arguments.extend(["--test".into(), target.to_owned()]);
            job.witnesses = targets.included_in(name, target, &mut tests);
            narrow.push(job);
        }
        if tests.is_empty() {
            continue;
        }
        let filters = targets.filters(name, &tests);
        let names: Vec<String> = tests.iter().map(ToString::to_string).collect();
        if !options.fail_fast && c.features.is_empty() && libraries.add(name, &filters, &names) {
            libraries.priority =
                Priority::strongest(libraries.priority.take(), priorities.get(name));
            continue;
        }
        let mut job = Job::cargo(Kind::Test, manifest, [name.clone()], &features);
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

// A quick pass is always partial. Build new probes from names in this plan,
// never from the contents of a JUnit file. Leave the complete schedule intact.
fn first_jobs(
    manifest: &Utf8Path,
    targets: &targets::Targets,
    symbols: Option<&ReferenceGraph>,
    plan: &TestPlan,
    history: &timing::History,
    limit: usize,
    options: &Options,
) -> Result<Vec<Job>, Failure> {
    let mut priorities = symbols
        .filter(|_| options.prioritize_similar)
        .map(|g| priority::scores(g, plan, true))
        .unwrap_or_default();
    let mut probes = Vec::new();
    for (package, scope) in &plan.crates {
        let names = scope.selection.names().unwrap_or(&scope.traced_tests);
        let features: Vec<_> = scope
            .features
            .iter()
            .map(|f| format!("{package}/{f}"))
            .collect();
        for test in names {
            let key = (package.clone(), test.clone());
            let priority = priorities.remove(&key);
            let filter = targets.probe(package, test, history);
            let mut job = Job::cargo(Kind::Test, manifest, [package.clone()], &features);
            job.arguments.extend(filter.flags);
            job.witnesses = filter.witnesses;
            job.priority = priority;
            job.select(vec![test.to_string()]);
            probes.push(job);
        }
    }
    probes.sort_by(|a, b| Priority::compare(&b.priority, &a.priority));
    history.order(&mut probes);
    probes.retain(|job| job.timing.is_some());
    if probes.is_empty() {
        return Err(
            "no measured individual tests in this plan; use --stage test for the selected scope"
                .into(),
        );
    }
    probes.truncate(limit);
    if options.fail_fast {
        return Ok(probes);
    }
    Ok(batch(probes, history))
}

// One Cargo startup per consecutive group of compatible exact filters.
fn batch(probes: Vec<Job>, history: &timing::History) -> Vec<Job> {
    let mut batched: Vec<Job> = Vec::new();
    for job in probes {
        let prefix = |j: &Job| j.arguments.len() - j.expected.len();
        if let Some(last) = batched.last_mut()
            && last.arguments[..prefix(last)] == job.arguments[..prefix(&job)]
        {
            last.arguments.extend(job.expected.iter().cloned());
            last.expected.extend(job.expected);
            last.witnesses.extend(job.witnesses);
            last.priority = Priority::strongest(last.priority.take(), job.priority.as_ref());
        } else {
            batched.push(job);
        }
    }
    for job in &mut batched {
        job.timing = history.estimate(job);
    }
    batched
}
