use std::collections::{BTreeMap, BTreeSet};
use std::process::{Command, ExitCode};
use std::time::Instant;

use camino::{Utf8Path, Utf8PathBuf};
use clap::{Parser, Subcommand, ValueEnum};
use pion::checks;
use pion::git::{self, Revision};
use pion::lockfile::Lockfile;
use pion::manifest::ManifestChange;
use pion::reach::{LockPair, Reach, ReachReason};
use pion::{
    ChangeSet, Narrowing, Planner, Reason, RepoPath, Selection, TestPlan, WorkspaceGraph, audit,
    scenario,
};

mod agent;
mod catalog;
mod cli;
mod comparison;
mod design;
mod experiment;
mod findings;
mod highlight;
mod improve;
mod indexing;
mod insights;
mod mutate;
mod observed;
mod policy;
mod priorities;
mod process;
mod quality;
mod relocation;
mod reuse;
mod review;
mod selection;
mod self_update;
mod serve;
use selection::{Level, Selected, Selecting, two_revisions};
mod similarity;
mod source;
mod space;
mod timeline;
mod trace;
mod verification;
mod verify;

use cli::{Failure, reference_graph, say};
use review::{describe, describe_scenario};

/// `cargo pion ...` arrives as `cargo-pion pion ...`.
#[derive(Parser)]
#[command(name = "cargo", bin_name = "cargo")]
enum Cargo {
    /// Review Rust design changes and select the checks they affect
    #[command(subcommand, version)]
    Pion(Action),
}

#[derive(Subcommand)]
enum Action {
    /// Print which tests to run for the changes since a revision
    Plan(PlanArgs),
    /// Print whether the changes since a revision reach what a crate ships
    Reach(ReachArgs),
    /// Print a plan saved with `plan --format json` in another format
    Render(RenderArgs),
    /// Run the selected tests with cargo-nextest
    Run(RunArgs),
    /// Plan or execute focused Cargo checks, tests and external verification
    Verify(VerifyArgs),
    #[command(flatten)]
    Review(ReviewAction),
    /// List the failed tests of a full run that a plan did not select
    Audit(AuditArgs),
    /// Print what would run if given lines changed, one JSON object per line
    Impact(ImpactArgs),
    /// Replace this cargo-pion with the latest build from GitHub
    SelfUpdate(self_update::Args),
}

#[derive(Subcommand)]
enum ReviewAction {
    /// Compare a trusted Git revision with the working tree and save Space, evidence and a plan
    Review(comparison::Args),
    /// Ask a trusted agent for refactorings and check a patch in disposable copies
    Improve(improve::Args),
    /// Build the index `plan --scip` reads, with rust-analyzer
    Index(IndexArgs),
    /// Generate a standalone 3D HTML graph of the workspace
    Space(space::Args),
    /// Find file cycles, dependencies, paths to tests and files that change together
    Insights(insights::Args),
    /// Preview small Rust mutations or test them in disposable checkouts
    Mutate(mutate::Args),
    /// Trace synchronous calls during offline workspace tests in disposable copies
    Trace(trace::Args),
}

#[derive(clap::Args)]
struct PlanArgs {
    #[command(flatten)]
    selecting: Selecting,
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
    /// Exit with status 2 when a changed file is covered by no rule
    #[arg(long)]
    deny_uncovered: bool,
}

#[derive(clap::Args)]
struct ReachArgs {
    /// Revision to compare against (branch, tag or commit)
    #[arg(long)]
    base: Revision,
    /// Revision to decide for; the working tree when omitted
    #[arg(long)]
    head: Option<Revision>,
    /// Path to the workspace `Cargo.toml`
    #[arg(long, default_value = "Cargo.toml")]
    manifest_path: Utf8PathBuf,
    /// A workspace crate that is released as a binary; repeatable
    #[arg(long = "package", value_name = "NAME", required = true)]
    packages: Vec<String>,
    #[arg(long, value_enum, default_value_t = ReachFormat::Text)]
    format: ReachFormat,
}

#[derive(Clone, Copy, ValueEnum)]
enum ReachFormat {
    /// Each crate, whether the change reaches it, and why
    Text,
    /// The whole answer as JSON
    Json,
}

#[derive(clap::Args)]
struct RenderArgs {
    /// A plan written by `cargo pion plan --format json`
    #[arg(long)]
    plan: Utf8PathBuf,
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
}

#[derive(clap::Args)]
struct RunArgs {
    #[command(flatten)]
    selecting: Selecting,
    /// Arguments passed on to `cargo nextest run`
    #[arg(last = true)]
    nextest_args: Vec<String>,
}

#[derive(clap::Args)]
struct VerifyArgs {
    #[command(flatten)]
    selecting: Selecting,
    #[command(flatten)]
    verify: verify::Options,
}

#[derive(clap::Args)]
struct IndexArgs {
    /// Path to the workspace `Cargo.toml`
    #[arg(long, default_value = "Cargo.toml")]
    manifest_path: Utf8PathBuf,
    /// Reuse an index only for the same Git-visible inputs, tools and external context
    #[arg(long, requires = "context", value_name = "DIR")]
    reuse_dir: Option<Utf8PathBuf>,
    /// Opaque identity of ignored or generated inputs and configuration
    #[arg(long, requires = "reuse_dir", value_name = "ID")]
    context: Option<String>,
    /// Refresh a cached SCIP index for verified line moves and simple scalar edits
    #[arg(long, requires = "reuse_dir")]
    incremental: bool,
    /// Where to write the index
    #[arg(long, default_value = "target/pion/index.scip")]
    output: Utf8PathBuf,
}

#[derive(clap::Args)]
struct AuditArgs {
    /// A plan written by `cargo pion plan --format json`
    #[arg(long)]
    plan: Utf8PathBuf,
    /// A JUnit report of a run of every test (cargo-nextest writes one)
    #[arg(long)]
    junit: Vec<Utf8PathBuf>,
    /// A log with the output of `cargo test`, such as a CI job log
    #[arg(long)]
    libtest: Vec<Utf8PathBuf>,
    /// Output the full-run counts and the missed failures
    #[arg(long, value_enum, default_value_t = AuditFormat::Text)]
    format: AuditFormat,
}

#[derive(Clone, Copy, ValueEnum)]
enum AuditFormat {
    Text,
    Json,
}

#[derive(clap::Args)]
struct ImpactArgs {
    /// Path to the workspace `Cargo.toml`
    #[arg(long, default_value = "Cargo.toml")]
    manifest_path: Utf8PathBuf,
    /// A SCIP index of the working tree (see `cargo pion index`)
    #[arg(long, required_unless_present = "refs")]
    scip: Option<Utf8PathBuf>,
    /// A directory of reference records written by `pion-rustc`
    #[arg(long, value_name = "DIR", conflicts_with = "scip")]
    refs: Option<Utf8PathBuf>,
    /// A directory of API scenario files to select from; repeatable
    #[arg(long = "scenarios", value_name = "DIR")]
    scenario_dirs: Vec<Utf8PathBuf>,
    /// Lines to treat as changed, as `path:line` with the path relative to
    /// the repository root and the line one-based
    #[arg(required = true, value_name = "PATH:LINE")]
    lines: Vec<String>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    /// Crates, tests and scenarios, with the reasons they were selected
    Text,
    /// The whole plan as JSON
    Json,
    /// A filterset for `cargo nextest run -E`
    Nextest,
    /// The selected crates, one per line
    Packages,
    /// A GitHub Actions matrix: one entry per crate, with its filterset
    GithubMatrix,
    /// The selected scenario files, one per line
    Scenarios,
    /// Arguments for `cargo test`, one invocation per line: first the crates
    /// that run every test, then the crates that run some, with the names
    CargoTest,
    /// `key=value` lines to append to `$GITHUB_OUTPUT`: everything later
    /// jobs need, from one run of pion
    GithubOutput,
    /// Markdown for the GitHub Actions job summary
    GithubSummary,
}

impl ReviewAction {
    fn run(self) -> Result<ExitCode, Failure> {
        match self {
            Self::Review(args) => comparison::run(&args),
            Self::Improve(args) => improve::run(&args),
            Self::Index(args) => index(&args),
            Self::Space(args) => write_space(&args),
            Self::Insights(args) => insights::run(&args),
            Self::Mutate(args) => mutate::run(&args),
            Self::Trace(args) => trace::run(&args),
        }
    }
}

fn main() -> ExitCode {
    let Cargo::Pion(action) = Cargo::parse();
    let result = match action {
        Action::Plan(args) => plan(&args),
        Action::Reach(args) => reach(&args),
        Action::Render(args) => render(&args),
        Action::Run(args) => run(&args),
        Action::Verify(args) => verify_selection(&args),
        Action::Review(action) => action.run(),
        Action::Audit(args) => audit_plan(&args),
        Action::Impact(args) => impact(&args),
        Action::SelfUpdate(args) => self_update::run(&args),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn plan(args: &PlanArgs) -> Result<ExitCode, Failure> {
    let (changes, plan) = select(&args.selecting)?;
    print_plan(&plan, args.format, Some(changes.files().len()))?;
    if args.deny_uncovered && !plan.uncovered.is_empty() {
        return Ok(ExitCode::from(2));
    }
    Ok(ExitCode::SUCCESS)
}

/// Planning reads the whole reference graph, so a caller that wants several
/// formats plans once, saves the plan as JSON and renders the rest from it.
fn render(args: &RenderArgs) -> Result<ExitCode, Failure> {
    let plan = read_saved_plan(&args.plan)?;
    print_plan(&plan, args.format, None)?;
    Ok(ExitCode::SUCCESS)
}

fn read_saved_plan(path: &Utf8Path) -> Result<TestPlan, Failure> {
    Ok(serde_json::from_reader(std::io::BufReader::new(
        std::fs::File::open(path)?,
    ))?)
}

fn write_space(args: &space::Args) -> Result<ExitCode, Failure> {
    let plan = args.plan.as_deref().map(read_saved_plan).transpose()?;
    space::write(args, plan.as_ref())?;
    say!("{}", args.output);
    if let Some(address) = args.serve {
        let listener = serve::bind(address)?;
        let bound = listener.local_addr()?;
        if address.port() != 0 && bound.port() != address.port() {
            say!("{address} is in use");
        }
        say!("serving http://{bound} (Ctrl-C to stop)");
        serve::serve(&listener, &args.output)?;
    }
    Ok(ExitCode::SUCCESS)
}

/// `changed_files` is known while planning and not kept in a saved plan.
fn print_plan(
    plan: &TestPlan,
    format: Format,
    changed_files: Option<usize>,
) -> Result<(), Failure> {
    match format {
        Format::Json => say!("{}", serde_json::to_string_pretty(plan)?),
        Format::Nextest => match plan.nextest_filterset() {
            Some(filterset) => {
                say!("{filterset}");
                let features = plan.features();
                if !features.is_empty() {
                    // A filterset cannot say how to build; tell the caller.
                    eprintln!("note: build with --features {}", features.join(","));
                }
            }
            None => eprintln!("no Rust test is affected"),
        },
        Format::Packages => {
            for package in plan.crates.keys() {
                say!("{package}");
            }
        }
        Format::GithubMatrix => {
            say!(
                "{}",
                serde_json::json!({ "include": plan.matrix_include() })
            );
        }
        Format::GithubOutput => {
            for (key, value) in plan.github_outputs() {
                say!("{key}={value}");
            }
        }
        Format::GithubSummary => say!("{}", review::PlanReview::new(plan).markdown()),
        Format::Scenarios => {
            for scenario in plan.scenarios.keys() {
                say!("{scenario}");
            }
        }
        Format::CargoTest => {
            for arguments in plan.cargo_test_arguments() {
                say!("{}", arguments.join(" "));
            }
        }
        Format::Text => print_text(changed_files, plan),
    }
    Ok(())
}

fn run(args: &RunArgs) -> Result<ExitCode, Failure> {
    let (_, plan) = select(&args.selecting)?;
    for (id, check) in &plan.checks {
        if check.selected {
            eprintln!("selected external verification job {id} (run it separately)");
        }
    }
    let Some(filterset) = plan.nextest_filterset() else {
        eprintln!("no Rust test is affected");
        return Ok(ExitCode::SUCCESS);
    };
    // A filterset chooses among the tests nextest has built; it does not
    // limit what gets built. Naming the crates does.
    let packages = plan
        .crates
        .keys()
        .flat_map(|package| ["--package", package.as_str()]);
    let features = plan.features();
    let features = (!features.is_empty())
        .then(|| ["--features".to_owned(), features.join(",")])
        .into_iter()
        .flatten();
    let status = Command::new("cargo")
        .args(["nextest", "run", "--manifest-path"])
        .arg(&args.selecting.manifest_path)
        .args(packages)
        .args(plan.integration_arguments())
        .args(features)
        .args(["-E", &filterset])
        .args(&args.nextest_args)
        .status()?;
    Ok(if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn index(args: &IndexArgs) -> Result<ExitCode, Failure> {
    let manifest = args.manifest_path.canonicalize_utf8()?;
    let workspace = manifest.parent().ok_or("the manifest path has no parent")?;
    let log_path = Utf8PathBuf::from(format!("{}.log", args.output));
    let started = Instant::now();
    let reuse = args.reuse_dir.as_deref().zip(args.context.as_deref());
    let outcome = indexing::prepare(workspace, &args.output, &log_path, reuse, args.incremental)?;
    let diagnostics = std::fs::read(&log_path)?;
    let log = String::from_utf8_lossy(&diagnostics);
    print_index_status(outcome);
    let size = std::fs::metadata(&args.output)?.len();
    say!(
        "{} ({} MB, {} s)",
        args.output,
        size / 1_000_000,
        started.elapsed().as_secs()
    );
    let diagnostics = summarize_diagnostics(&log);
    if !diagnostics.is_empty() {
        say!("rust-analyzer diagnostics (full log: {log_path}):");
    }
    for (kind, count) in diagnostics {
        say!("  {count:>6}  {kind}{}", diagnostic_note(&kind));
    }
    Ok(ExitCode::SUCCESS)
}

fn print_index_status(outcome: indexing::Outcome) {
    match outcome {
        indexing::Outcome::Reused => say!("Reused matching index and diagnostic log."),
        indexing::Outcome::Updated(n) => say!(
            "Incrementally updated {n} SCIP documents. Diagnostics are from the last full index."
        ),
        indexing::Outcome::Generated => {}
    }
}

const OMITTED_DEFINITION: &str = "Bug: definition";

/// Counts rust-analyzer's `ERROR` and `WARN` lines by message, most frequent
/// first. The part of a message that names a place or an id is dropped so
/// that repeats of one problem count together.
fn summarize_diagnostics(log: &str) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for line in log.lines() {
        let message = ["ERROR ", "WARN "]
            .iter()
            .find_map(|level| line.split_once(level).map(|(_, message)| message));
        let Some(message) = message else { continue };
        // The colon in this diagnostic is part of its name.
        let kind = if message.starts_with(OMITTED_DEFINITION) {
            OMITTED_DEFINITION
        } else {
            [" def=", " at ", ": ", "("]
                .iter()
                .filter_map(|cut| message.find(cut))
                .min()
                .map_or(message, |end| &message[..end])
        };
        *counts.entry(kind.trim().to_owned()).or_default() += 1;
    }
    let mut kinds: Vec<(String, usize)> = counts.into_iter().collect();
    kinds.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    kinds
}

/// What a known diagnostic means for selection.
fn diagnostic_note(kind: &str) -> &'static str {
    if kind.starts_with("Encountered enclosing definition with no name") {
        "\n          harmless: an item inside a function body has no named parent; \
         pion does not read that field"
    } else if kind == OMITTED_DEFINITION {
        "\n          rust-analyzer omitted a definition from the index. \
         Some references to it may be missing."
    } else {
        ""
    }
}

fn audit_plan(args: &AuditArgs) -> Result<ExitCode, Failure> {
    let plan = read_saved_plan(&args.plan)?;
    if args.junit.is_empty() && args.libtest.is_empty() {
        return Err("give the results of a full run with --junit or --libtest".into());
    }
    let mut outcomes = Vec::new();
    for path in &args.junit {
        outcomes.extend(audit::read_junit(&std::fs::read_to_string(path)?));
    }
    for path in &args.libtest {
        // CI logs can hold bytes that are not UTF-8.
        let log = String::from_utf8_lossy(&std::fs::read(path)?).into_owned();
        outcomes.extend(audit::read_libtest(&log));
    }
    let report = audit::summarize(&plan, &outcomes);
    match args.format {
        AuditFormat::Text => {
            say!(
                "{} test(s) ran, {} failed, {} failure(s) the plan did not select",
                report.observed,
                report.failed,
                report.missed.len()
            );
            for miss in &report.missed {
                say!("  {} {}", miss.executable(), miss.test);
            }
        }
        AuditFormat::Json => say!("{}", serde_json::to_string_pretty(&report)?),
    }
    Ok(if report.missed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn reach(args: &ReachArgs) -> Result<ExitCode, Failure> {
    let manifest = args.manifest_path.canonicalize_utf8()?;
    let manifest_dir = manifest.parent().ok_or("the manifest path has no parent")?;
    let repository = git::repository_root(manifest_dir)?.canonicalize_utf8()?;
    let head = args.head.as_ref();

    let graph = WorkspaceGraph::load(&manifest, &repository)?;
    let paths = git::changed_paths(&repository, &args.base, head)?;
    let locks = two_revisions(&repository, &args.base, head, graph.lockfile(), &paths)?
        .map(|(before, after)| (Lockfile::parse(&before), Lockfile::parse(&after)));
    let manifest_change =
        two_revisions(&repository, &args.base, head, graph.root_manifest(), &paths)?
            .map(|(before, after)| ManifestChange::between(&before, &after));

    let mut packages = BTreeSet::new();
    for name in &args.packages {
        let package = graph
            .package(name)
            .ok_or_else(|| format!("`{name}` is not a crate of this workspace"))?;
        packages.insert(package);
    }
    let changes = ChangeSet::classify(paths, &graph);
    let mut reach = Reach::new(&graph);
    if let Some((base, head)) = &locks {
        reach = reach.with_locks(LockPair { base, head });
    }
    if let Some(change) = &manifest_change {
        reach = reach.with_manifest_change(change);
    }
    let report = reach.of(&changes, &packages)?;

    match args.format {
        ReachFormat::Json => say!("{}", serde_json::to_string_pretty(&report)?),
        ReachFormat::Text => {
            for (package, reach) in &report.packages {
                if !reach.reached {
                    say!("{package}: not reached");
                    continue;
                }
                say!("{package}: reached");
                // A wide change gives hundreds of reasons; a few explain it.
                const SHOWN: usize = 5;
                for reason in reach.reasons.iter().take(SHOWN) {
                    say!("  {}", describe_reach(reason));
                }
                if reach.reasons.len() > SHOWN {
                    say!("  ... and {} more", reach.reasons.len() - SHOWN);
                }
            }
            if !report.outside.is_empty() {
                say!(
                    "{} changed file(s) outside every crate",
                    report.outside.len()
                );
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn describe_reach(reason: &ReachReason) -> String {
    match reason {
        ReachReason::FileChanged { path, package } => format!("changed in {package}: {path}"),
        ReachReason::LockChanged { name, version } => {
            format!("resolved differently: {name} {version}")
        }
        ReachReason::WorkspaceDependencyChanged { name } => {
            format!("workspace dependency changed: {name}")
        }
        ReachReason::WorkspaceGlobal { path } => format!("changes every build: {path}"),
    }
}

/// Plans for each given line on its own, as if only that line had changed.
/// Each result also carries the number of crates the crate-level plan would
/// run, to show what the reference graph saves.
fn impact(args: &ImpactArgs) -> Result<ExitCode, Failure> {
    let manifest = args.manifest_path.canonicalize_utf8()?;
    let manifest_dir = manifest.parent().ok_or("the manifest path has no parent")?;
    let repository = git::repository_root(manifest_dir)?.canonicalize_utf8()?;
    let graph = WorkspaceGraph::load(&manifest, &repository)?;
    let symbols = reference_graph(args.scip.as_deref(), args.refs.as_deref(), &graph, |path| {
        std::fs::read_to_string(repository.join(path.as_path())).ok()
    })?
    .ok_or("give --scip or --refs")?;
    let (scenarios, scenario_roots) = scenario::discover(
        &args.scenario_dirs,
        &repository,
        &graph,
        Some(&symbols),
        |path| std::fs::read_to_string(repository.join(path.as_path())).ok(),
    )?;

    for target in &args.lines {
        let (file, line) = target
            .rsplit_once(':')
            .ok_or_else(|| format!("`{target}` is not `path:line`"))?;
        let line: u32 = line.parse()?;
        let path = RepoPath::parse(file)?;
        let changes = ChangeSet::classify([path.clone()], &graph);
        let lines = BTreeMap::from([(
            path.clone(),
            vec![git::ChangedLine {
                line: line.saturating_sub(1),
                gap_to: None,
                text: None,
                addition_only: false,
            }],
        )]);
        let narrowed = Planner::new(&graph)
            .with_narrowing(Narrowing {
                symbols: &symbols,
                lines: &lines,
            })
            .with_scenarios(&scenarios, &scenario_roots)
            .plan(&changes)?;
        let crate_level = TestPlan::for_changes(&changes, &graph)?;

        let whole = narrowed
            .crates
            .values()
            .filter(|plan| plan.selection == Selection::All)
            .count();
        let tests: usize = narrowed
            .crates
            .values()
            .map(|plan| match &plan.selection {
                Selection::All => 0,
                Selection::Tests(tests) | Selection::Targets { tests, .. } => tests.len(),
            })
            .sum();
        let definition = symbols
            .definitions_at_line(&path, line.saturating_sub(1))
            .into_iter()
            .next()
            .map(ToString::to_string);
        let fallbacks: BTreeSet<String> = narrowed
            .crates
            .values()
            .flat_map(|plan| &plan.reasons)
            .filter_map(|reason| match reason {
                Reason::FellBack { cause } => Some(describe(&Reason::FellBack {
                    cause: cause.clone(),
                })),
                _ => None,
            })
            .collect();
        say!(
            "{}",
            serde_json::json!({
                "path": path,
                "line": line,
                "definition": definition,
                "crate_level_crates": crate_level.crates.len(),
                "whole_crates": whole,
                "narrowed_crates": narrowed.crates.len() - whole,
                "tests": tests,
                "scenarios": narrowed.scenarios.len(),
                "scenarios_total": scenarios.len(),
                "fallbacks": fallbacks,
            })
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// Reads the workspace and the change, and plans with every input given.
fn select(args: &Selecting) -> Result<(ChangeSet, TestPlan), Failure> {
    let selected = select_inputs(args, false)?;
    Ok((selected.changes, selected.plan))
}

fn verify_selection(args: &VerifyArgs) -> Result<ExitCode, Failure> {
    let start = Instant::now();
    if args.selecting.min_level != Level::All {
        return Err(
            "verify requires all reference levels; use plan for narrower experiments".into(),
        );
    }
    args.verify.validate()?;
    let selected = select_inputs(&args.selecting, true)?;
    let schedule = verify::Schedule::new(
        &args.selecting.manifest_path,
        &selected.graph,
        selected.symbols.as_ref(),
        selected.build.expect("verification build scope"),
        selected.changes,
        selected.plan,
        &args.verify,
    )?;
    verify::run(schedule, &args.verify, start)
}

fn select_inputs(args: &Selecting, verify: bool) -> Result<Selected, Failure> {
    let mut selected = selection::compute(args, verify)?;
    if let Some(manifest) = &args.checks {
        select_checks(
            manifest,
            &selected.repository,
            args.head.as_ref(),
            &selected.changes,
            &mut selected.plan,
        )?;
    }
    Ok(selected)
}

fn select_checks(
    path: &Utf8Path,
    repository: &Utf8Path,
    head: Option<&Revision>,
    changes: &ChangeSet,
    plan: &mut TestPlan,
) -> Result<(), Failure> {
    let path = path.canonicalize_utf8()?;
    let repo_path = path
        .strip_prefix(repository)
        .ok()
        .map(|path| RepoPath::parse(path.as_str()))
        .transpose()?;
    let text = match (repo_path.as_ref(), head) {
        (Some(path), Some(head)) => git::file_at(repository, head, path)?.ok_or_else(|| {
            format!("verification manifest {path} is missing at the planned revision")
        })?,
        _ => std::fs::read_to_string(&path)?,
    };
    let manifest = checks::Manifest::parse(&text).map_err(|error| format!("{path}: {error}"))?;
    let mut available = git::tracked_inputs(repository, head, &manifest.paths())?;
    if head.is_none() {
        available.retain(|path| checks::available_in_checkout(repository, path));
    }
    plan.checks = manifest.select(changes, repo_path.as_ref(), &available, &mut plan.uncovered);
    Ok(())
}

fn print_evidence(plan: &TestPlan) {
    if let Some(trace) = &plan.trace {
        say!(
            "  Runtime trace from {} tests, {} matched probes, {} excluded, {} stale files",
            trace.baseline_tests,
            trace.matched_probes,
            trace.excluded_probes,
            trace.stale_files.len()
        );
    }
    for (path, locations) in &plan.scopes {
        for (line, scope) in locations {
            say!(
                "  {:?} at {path}:{line} reaches {} definition(s)",
                scope.kind,
                scope.definitions.len()
            );
        }
    }
    for path in &plan.documentation {
        say!("  Documentation outside Rust scope: {path}");
    }
}

fn print_crates(plan: &TestPlan) {
    for (package, crate_plan) in &plan.crates {
        let features = if crate_plan.features.is_empty() {
            String::new()
        } else {
            let names: Vec<&str> = crate_plan.features.iter().map(String::as_str).collect();
            format!(", with features: {}", names.join(", "))
        };
        match &crate_plan.selection {
            Selection::All => say!("\n{package} (all tests{features})"),
            Selection::Tests(tests) | Selection::Targets { tests, .. } => {
                say!("\n{package} ({} named test(s){features})", tests.len());
                for target in crate_plan.selection.integration() {
                    say!("  integration target: {target}");
                }
                for test in tests {
                    say!("  test: {test}");
                }
            }
        }
        for reason in &crate_plan.reasons {
            say!("  {}", describe(reason));
        }
    }
}

fn print_text(changed_files: Option<usize>, plan: &TestPlan) {
    let changed = changed_files.map_or(String::new(), |count| format!("{count} changed file(s), "));
    say!(
        "{changed}{} crate(s) and {} scenario(s) to test",
        plan.crates.len(),
        plan.scenarios.len()
    );
    print_evidence(plan);
    print_crates(plan);
    for (scenario, reasons) in &plan.scenarios {
        say!("\n{scenario}");
        for reason in reasons {
            say!("  {}", describe_scenario(reason));
        }
    }
    for (id, check) in &plan.checks {
        let status = if check.selected {
            "selected"
        } else {
            "unchanged inputs"
        };
        say!("\nverification check {id} ({status})");
        for reason in &check.reasons {
            say!("  {reason}");
        }
    }
    if !plan.uncovered.is_empty() {
        say!("\nnot covered by any rule:");
        for path in &plan.uncovered {
            say!("  {path}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{diagnostic_note, summarize_diagnostics};

    #[test]
    fn index_reports_omitted_definitions_separately_from_other_diagnostics() {
        let log = "ERROR Bug: definition at src/scip.rs:67:16-67:21 should have been in an SCIP document but was not.
ERROR Bug: definition at src/change/path.rs:8:16-8:21 should have been in an SCIP document but was not.
WARN Encountered enclosing definition with no name def=Module(...)
WARN file not found: src/example.rs
INFO indexing finished";
        let summary = summarize_diagnostics(log);
        assert_eq!(
            summary,
            [
                ("Bug: definition".to_owned(), 2),
                (
                    "Encountered enclosing definition with no name".to_owned(),
                    1
                ),
                ("file not found".to_owned(), 1),
            ]
        );
        assert!(diagnostic_note(&summary[0].0).contains("references"));
        assert!(diagnostic_note(&summary[1].0).contains("harmless"));
        assert!(diagnostic_note(&summary[2].0).is_empty());
    }
}
