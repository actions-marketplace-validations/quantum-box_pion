//! Load both sides of a change once for plan, run and verify. The build
//! plan uses Cargo relationships before tests are narrowed by symbol.
pub(crate) mod roles;
mod runtime;
mod structure;
use crate::cli::{Failure, reference_graph};
use camino::{Utf8Path, Utf8PathBuf};
use clap::ValueEnum;
use pion::git::{self, ChangedLine, Revision, Side};
use pion::lockfile::Lockfile;
use pion::manifest::ManifestChange;
use pion::scip::Index;
use pion::symbols::SelectionLevel;
use pion::{
    ChangeSet, Narrowing, PackageName, Planner, ReferenceGraph, RepoPath, TestPlan, WorkspaceGraph,
    scenario,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(clap::Args)]
pub struct Selecting {
    /// Revision to compare against (branch, tag or commit)
    #[arg(long)]
    base: Revision,
    /// Revision to plan for; the working tree when omitted
    #[arg(long)]
    pub head: Option<Revision>,
    /// Path to the workspace `Cargo.toml`
    #[arg(long, default_value = "Cargo.toml")]
    pub manifest_path: Utf8PathBuf,
    /// A SCIP index of the working tree (see `cargo pion index`). With it,
    /// a change inside a crate selects only the tests that reach it
    #[arg(long)]
    scip: Option<Utf8PathBuf>,
    /// A directory of reference records written by `pion-rustc` while the
    /// workspace compiled. An alternative to `--scip` that costs no separate
    /// analysis
    #[arg(long, value_name = "DIR", conflicts_with = "scip")]
    refs: Option<Utf8PathBuf>,
    /// Add tests observed by `pion trace --format json` on the indexed revision
    #[arg(long, value_name = "JSON")]
    trace: Option<Utf8PathBuf>,
    /// Which revision the index or the records describe. `base` lets one
    /// index, built once for a commit, serve every change made on top of it
    #[arg(long, value_enum, default_value_t = Indexed::Head, alias = "refs-revision")]
    scip_revision: Indexed,
    /// For SCIP body-only changes, drop metadata or also router registration paths.
    #[arg(long, value_enum, default_value_t = Level::All)]
    pub min_level: Level,
    /// A directory of API scenario files to select from; repeatable
    #[arg(long = "scenarios", value_name = "DIR")]
    scenario_dirs: Vec<Utf8PathBuf>,
    /// TOML manifest of verification jobs and their repository inputs
    #[arg(long, value_name = "FILE")]
    pub checks: Option<Utf8PathBuf>,
    /// Keep only the tests of the crates this workspace crate is built from
    /// (itself and its normal and build dependencies), and the scenarios
    /// that belong to one of them. For testing one deployable; repeatable
    #[arg(long = "for-package", value_name = "NAME")]
    for_packages: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Indexed {
    /// The revision given as `--base`
    Base,
    /// The working tree
    Head,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Level {
    /// Keep every reference and all standard fallbacks.
    All,
    /// Skip metadata-only paths, keeping possible HTTP dispatch.
    Runtime,
    /// Also skip paths that rely on a router registration to reach the test.
    Direct,
}

/// The text of `path` at the base and at the head, when `path` is among the
/// changed files and exists at both.
pub fn two_revisions(
    repository: &Utf8Path,
    base: &Revision,
    head: Option<&Revision>,
    path: Option<RepoPath>,
    changed: &[RepoPath],
) -> Result<Option<(String, String)>, Failure> {
    let Some(path) = path.filter(|path| changed.contains(path)) else {
        return Ok(None);
    };
    let before = git::file_at(repository, base, &path)?;
    let after = match head {
        Some(head) => git::file_at(repository, head, &path)?,
        None => std::fs::read_to_string(repository.join(path.as_path())).ok(),
    };
    Ok(before.zip(after))
}

pub struct Selected {
    pub repository: Utf8PathBuf,
    pub changes: ChangeSet,
    pub plan: TestPlan,
    pub build: Option<TestPlan>,
    pub graph: WorkspaceGraph,
    pub symbols: Option<ReferenceGraph>,
}

fn project(args: &Selecting) -> Result<(Utf8PathBuf, WorkspaceGraph), Failure> {
    let manifest = args.manifest_path.canonicalize_utf8()?;
    let directory = manifest.parent().ok_or("the manifest path has no parent")?;
    let repository = git::repository_root(directory)?.canonicalize_utf8()?;
    let graph = WorkspaceGraph::load(&manifest, &repository)?;
    Ok((repository, graph))
}

pub fn compute(args: &Selecting, verify: bool) -> Result<Selected, Failure> {
    let (repository, graph) = project(args)?;
    let paths = git::changed_paths(&repository, &args.base, args.head.as_ref())?;
    let inputs = Inputs {
        args,
        graph: &graph,
        repo: &repository,
        paths: &paths,
    };
    let symbols = inputs.symbols()?;
    if args.trace.is_some() && symbols.is_none() {
        return Err("--trace requires --scip or --refs for the recorded revision".into());
    }
    let changes = ChangeSet::classify(paths.iter().cloned(), &graph);
    let (plan, build) = inputs.plans(&changes, symbols.as_ref(), verify)?;
    Ok(Selected {
        repository,
        graph,
        symbols,
        changes,
        plan,
        build,
    })
}

struct Inputs<'a> {
    args: &'a Selecting,
    graph: &'a WorkspaceGraph,
    repo: &'a Utf8Path,
    paths: &'a [RepoPath],
}
type Lines = BTreeMap<RepoPath, Vec<ChangedLine>>;

fn trivia(line: &ChangedLine) -> bool {
    line.gap_to.is_none()
        && !line.addition_only
        && line
            .text
            .as_deref()
            .is_some_and(|s| s.trim().is_empty() || s.trim_start().starts_with("//"))
}

impl Inputs<'_> {
    fn versions(&self, path: Option<RepoPath>) -> Result<Option<(String, String)>, Failure> {
        two_revisions(
            self.repo,
            &self.args.base,
            self.args.head.as_ref(),
            path,
            self.paths,
        )
    }

    fn lines(&self, side: Side) -> Result<Lines, Failure> {
        Ok(git::changed_lines(
            self.repo,
            &self.args.base,
            self.args.head.as_ref(),
            side,
        )?)
    }

    fn bodies_only(&self) -> Result<bool, Failure> {
        // Both sides must be within an existing body. Attributes, signatures
        // and additions or deletions of whole files stay conservative.
        let base = self.lines(Side::Base)?;
        let head = self.lines(Side::Head)?;
        for path in self.paths {
            if path.as_path().extension() != Some("rs") {
                return Ok(false);
            }
            let Some((before, after)) = self.versions(Some(path.clone()))? else {
                return Ok(false);
            };
            let within = |text: &str, lines: &Lines| {
                lines.get(path).is_some_and(|lines| {
                    pion::reference_syntax::within_function_bodies(text, lines)
                })
            };
            if !within(&before, &base) || !within(&after, &head) {
                return Ok(false);
            }
        }
        Ok(!self.paths.is_empty())
    }

    fn experimental(&self, index: &Utf8Path) -> Result<ReferenceGraph, Failure> {
        let mut syntax_files = BTreeSet::new();
        for needle in [
            "#[openapi",
            "routes!",
            "get_openapi",
            "macro_rules!",
            "fn fmt",
        ] {
            syntax_files.extend(git::files_containing(self.repo, &self.args.base, needle)?);
        }
        let level = match self.args.min_level {
            Level::All => SelectionLevel::All,
            Level::Runtime => SelectionLevel::Runtime,
            Level::Direct => SelectionLevel::Direct,
        };
        let index = Index::decode(&std::fs::read(index)?)?;
        Ok(ReferenceGraph::build_with_source(
            &index,
            self.graph,
            level,
            |path| {
                if syntax_files.contains(path) {
                    git::file_at(self.repo, &self.args.base, path)
                        .ok()
                        .flatten()
                } else {
                    None
                }
            },
        ))
    }

    fn symbols(&self) -> Result<Option<ReferenceGraph>, Failure> {
        let args = self.args;
        if args.min_level != Level::All {
            if let (Some(index), Indexed::Base) = (&args.scip, args.scip_revision)
                && args.scenario_dirs.is_empty()
                && self.bodies_only()?
            {
                return self.experimental(index).map(Some);
            }
            eprintln!(
                "Pion: using all reference levels; requires base SCIP, a body-only diff, and no scenario selection"
            );
        }
        reference_graph(
            args.scip.as_deref(),
            args.refs.as_deref(),
            self.graph,
            |path| self.read_indexed(path),
        )
    }

    fn read_indexed(&self, path: &RepoPath) -> Option<String> {
        let revision = match self.args.scip_revision {
            Indexed::Base => Some(&self.args.base),
            Indexed::Head => self.args.head.as_ref(),
        };
        match revision {
            Some(rev) => git::file_at(self.repo, rev, path).ok().flatten(),
            None => std::fs::read_to_string(self.repo.join(path.as_path())).ok(),
        }
    }

    fn scenarios(
        &self,
        symbols: Option<&ReferenceGraph>,
    ) -> Result<(Vec<scenario::Scenario>, Vec<RepoPath>), Failure> {
        // At the base revision, read only files that can register routes.
        let args = self.args;
        let routes = match args.scip_revision {
            Indexed::Base if symbols.is_some() && !args.scenario_dirs.is_empty() => {
                git::files_containing(self.repo, &args.base, ".route(")?
            }
            _ => BTreeSet::new(),
        };
        let read = |path: &RepoPath| match args.scip_revision {
            Indexed::Base => routes
                .contains(path)
                .then(|| git::file_at(self.repo, &args.base, path).ok().flatten())
                .flatten(),
            Indexed::Head => std::fs::read_to_string(self.repo.join(path.as_path())).ok(),
        };
        Ok(scenario::discover(
            &args.scenario_dirs,
            self.repo,
            self.graph,
            symbols,
            read,
        )?)
    }

    fn deployables(&self) -> Result<BTreeSet<PackageName>, Failure> {
        self.args
            .for_packages
            .iter()
            .map(|name| {
                self.graph
                    .package(name)
                    .ok_or_else(|| format!("{} is not a crate of this workspace", name).into())
            })
            .collect()
    }

    fn plans(
        &self,
        changes: &ChangeSet,
        symbols: Option<&ReferenceGraph>,
        verify: bool,
    ) -> Result<(TestPlan, Option<TestPlan>), Failure> {
        let lock = self
            .versions(self.graph.lockfile())?
            .map(|(before, after)| {
                Lockfile::parse(&after).changes_since(&Lockfile::parse(&before))
            });
        let manifest = self
            .versions(self.graph.root_manifest())?
            .map(|(before, after)| ManifestChange::between(&before, &after));
        let (scenarios, roots) = self.scenarios(symbols)?;
        let deployables = self.deployables()?;
        let roles = roles::detect(self.graph, self.repo, changes, self.args.head.as_ref())?;
        let mut planner = Planner::new(self.graph)
            .with_scenarios(&scenarios, &roots)
            .with_input_roles(&roles);
        if let Some(change) = &lock {
            planner = planner.with_lock_change(change);
        }
        if let Some(change) = &manifest {
            planner = planner.with_manifest_change(change);
        }
        if !deployables.is_empty() {
            planner = planner.for_deployables(&deployables);
        }
        self.narrow(planner, changes, symbols, &deployables, verify)
    }

    fn narrow(
        &self,
        planner: Planner<'_>,
        changes: &ChangeSet,
        symbols: Option<&ReferenceGraph>,
        deployables: &BTreeSet<PackageName>,
        verify: bool,
    ) -> Result<(TestPlan, Option<TestPlan>), Failure> {
        let (mut plan, mut build) = self.test_plan(planner, changes, symbols, verify)?;
        if !deployables.is_empty() {
            let built = self.graph.shipped(deployables)?.crates();
            if let Some(all) = &mut build {
                all.restrict_to(&built, |_| true);
            }
            plan.restrict_to(&built, |scenario| {
                self.graph
                    .owner_of(scenario)
                    .is_some_and(|owner| built.contains(owner))
            });
        }
        Ok((plan, build))
    }

    // A comment can share a replacement hunk with code. Only ignore it
    // when both revisions prove that no binding or reference was removed.
    fn validate_trivia(&self, lines: &mut Lines) -> Result<(), Failure> {
        for (path, changes) in lines {
            if path.as_path().extension() == Some("rs")
                && changes.iter().any(trivia)
                && let Some((before, after)) = self.versions(Some(path.clone()))?
                && crate::relocation::map(&before, &after).is_some()
            {
                changes.retain(|change| !trivia(change));
            }
        }
        Ok(())
    }

    fn index_changes(
        &self,
        symbols: &ReferenceGraph,
    ) -> Result<(Lines, pion::plan::Scopes), Failure> {
        if self.args.scip_revision == Indexed::Base {
            return Ok((self.lines(Side::Base)?, Default::default()));
        }
        let mut lines = self.lines(Side::Head)?;
        self.validate_trivia(&mut lines)?;
        let scopes = structure::resolve(
            symbols,
            &lines,
            |path| self.read_indexed(path),
            |path| Ok(git::file_at(self.repo, &self.args.base, path)?),
        )?;
        Ok((lines, scopes))
    }

    fn test_plan(
        &self,
        planner: Planner<'_>,
        changes: &ChangeSet,
        symbols: Option<&ReferenceGraph>,
        verify: bool,
    ) -> Result<(TestPlan, Option<TestPlan>), Failure> {
        let Some(symbols) = symbols else {
            let plan = planner.plan(changes)?;
            let build = verify.then(|| plan.clone());
            return Ok((plan, build));
        };
        let (lines, scopes) = self.index_changes(symbols)?;
        let build = verify.then(|| planner.plan(changes)).transpose()?;
        let planner = match &self.args.trace {
            Some(path) => {
                planner.with_observations(runtime::load(self.graph, symbols, path, |path| {
                    self.read_indexed(path)
                })?)
            }
            None => planner,
        };
        let plan = planner
            .with_scopes(scopes)
            .with_narrowing(Narrowing {
                symbols,
                lines: &lines,
            })
            .plan(changes)?;
        Ok((plan, build))
    }
}
