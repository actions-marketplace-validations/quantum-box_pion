//! CLI and Space share one report. Text previews are bounded, while JSON
//! preserves the links between symbols for a reviewer to follow.

mod near;
mod text;
use std::process::ExitCode;

use camino::Utf8PathBuf;
use clap::ValueEnum;
use pion::{ReferenceGraph, WorkspaceGraph, records, scenario};

use crate::catalog::Catalog;
use crate::cli::{Failure, say};
use crate::quality::{Options, Review};
use pion::symbols::SelectionLevel;

#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["scip", "refs"])))]
pub(super) struct Args {
    /// Path to the workspace Cargo.toml
    #[arg(long, default_value = "Cargo.toml")]
    manifest_path: Utf8PathBuf,
    /// A SCIP index of the working tree
    #[arg(long)]
    scip: Option<Utf8PathBuf>,
    /// Reference records written by pion-rustc
    #[arg(long, value_name = "DIR")]
    refs: Option<Utf8PathBuf>,
    /// Include API scenario paths from this directory (repeatable)
    #[arg(long = "scenarios", value_name = "DIR")]
    scenario_dirs: Vec<Utf8PathBuf>,
    /// Inspect up to N recent non-merge commits touching Rust files (1-5000)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=5000))]
    history: Option<u32>,
    #[command(flatten)]
    quality: Options,
    #[command(flatten)]
    similarity: near::Query,
    #[command(flatten)]
    agent: crate::agent::AgentOptions,
    /// Exit with code 2 for any policy violation
    #[arg(long, requires = "policy")]
    deny_violations: bool,
    /// Exit with code 2 for cycle groups absent from the latest snapshot
    #[arg(long, requires = "snapshot")]
    deny_new_cycles: bool,
    /// Exit with code 2 if a matched function loses its last Rust test path
    #[arg(long, requires = "snapshot")]
    deny_lost_tests: bool,
    /// Fail on design regressions or no comparable source-backed functions.
    #[arg(long, requires = "snapshot")]
    deny_regressions: bool,
    /// Exit with code 2 after reporting any file dependency cycles
    #[arg(long)]
    deny_cycles: bool,
    /// Maximum rows per section of text output or neighbors in a focused search
    #[arg(long, default_value_t = 10)]
    limit: usize,
    /// Print a summary or the complete machine-readable graph
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
    /// A scoped JSON review packet, or validated proposals with --agent
    Agent,
}

fn load_symbols(
    args: &Args,
    metadata: &Catalog,
    manifest: &camino::Utf8Path,
) -> Result<ReferenceGraph, Failure> {
    let root = &metadata.workspace_root;
    Ok(if let Some(dir) = &args.refs {
        // A failed compilation can leave JSON from the previous build.
        // Such a package cannot establish a cycle or a test path.
        let graph = WorkspaceGraph::load_workspace(manifest)?;
        let mut records = records::read_directory(dir)?;
        records.crates.retain(|record| {
            !records.unrecorded.contains(&record.package)
                && graph.package(&record.package).is_some()
        });
        ReferenceGraph::from_records(&records, &graph)
    } else {
        let index = metadata.review_index(args.scip.as_deref().ok_or("give --scip or --refs")?)?;
        let directories = metadata.directories();
        let documents = index.documents.iter().filter_map(|doc| {
            let path = pion::RepoPath::parse(&doc.relative_path).ok()?;
            let source = root.join(path.as_path());
            let owner = source
                .ancestors()
                .skip(1)
                .find_map(|dir| directories.get(dir))?;
            Some((doc, path, &metadata.packages[*owner].name))
        });
        ReferenceGraph::from_documents(documents, SelectionLevel::All, |path| {
            std::fs::read_to_string(root.join(path.as_path())).ok()
        })
    })
}

pub(super) fn run(args: &Args) -> Result<ExitCode, Failure> {
    if args.agent.requested() && !matches!(args.format, Format::Agent) {
        return Err("--agent, --focus and --include-code require --format agent".into());
    }
    let manifest = args.manifest_path.canonicalize_utf8()?;
    let metadata = Catalog::load(&manifest)?;
    let root = &metadata.workspace_root;
    let symbols = load_symbols(args, &metadata, &manifest)?;
    if symbols.paths().next().is_none() {
        return Err(
            "no indexed files matched this workspace; check the manifest and reference data".into(),
        );
    }
    let report = analyze(
        &symbols,
        &metadata,
        &args.scenario_dirs,
        args.history,
        &args.quality,
        !args.similarity.requested(),
        || Ok(WorkspaceGraph::load_workspace(&manifest)?),
    )?;
    if args.similarity.requested() {
        if matches!(args.format, Format::Agent) {
            return Err("--near requires text or JSON output".into());
        }
        args.similarity
            .print(&report, matches!(args.format, Format::Json), args.limit)?;
        return Ok(status(args, &report));
    }
    match args.format {
        Format::Text => text::print(&report, args.limit),
        Format::Json => say!("{}", serde_json::to_string_pretty(&report)?),
        Format::Agent => crate::agent::run(&args.agent, &report, root)?,
    }
    Ok(status(args, &report))
}

fn status(args: &Args, report: &Review) -> ExitCode {
    let delta = report
        .quality
        .timeline
        .last()
        .and_then(|s| s.delta.as_ref());
    if args.deny_cycles && !report.graph.cycles.is_empty()
        || args.deny_violations && report.quality.rules.iter().any(|rule| rule.violations > 0)
    {
        return ExitCode::from(2);
    }
    comparison_status(args, delta)
}

fn comparison_status(args: &Args, delta: Option<&crate::timeline::Delta>) -> ExitCode {
    if args.deny_new_cycles && delta.is_some_and(|d| !d.added_cycles.is_empty())
        || args.deny_regressions && delta.is_none_or(|d| d.blocks_regression_check())
        || args.deny_lost_tests && delta.is_some_and(|d| !d.lost_tests.is_empty())
    {
        return ExitCode::from(2);
    }
    ExitCode::SUCCESS
}

pub(super) fn analyze(
    symbols: &ReferenceGraph,
    metadata: &Catalog,
    dirs: &[Utf8PathBuf],
    history: Option<u32>,
    options: &Options,
    overview: bool,
    workspace: impl FnOnce() -> Result<WorkspaceGraph, Failure>,
) -> Result<Review, Failure> {
    let root = &metadata.workspace_root;
    let mut scenarios = if dirs.is_empty() {
        Vec::new()
    } else {
        scenario::discover(dirs, root, &workspace()?, Some(symbols), |path| {
            std::fs::read_to_string(root.join(path.as_path())).ok()
        })?
        .0
    };
    // Repeated or nested directories can cover the same scenario.
    scenarios.sort_by(|a, b| a.path.cmp(&b.path));
    scenarios.dedup_by(|a, b| a.path == b.path);
    let (mut report, lookup) = symbols.insights_with_lookup(&scenarios);
    if let Some(limit) = history {
        report.add_history(root, limit)?;
    }
    let mut review = Review::new(report, metadata, options, &lookup)?;
    if overview {
        review.quality.similarity.neighborhoods(&review.graph);
    }
    Ok(review)
}
