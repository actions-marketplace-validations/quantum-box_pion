//! Reconstruct a baseline without changing the user's checkout. All measurements
//! and the selection preview go through the same commands as a manual review.
use crate::catalog::Catalog;
use crate::cli::{Failure, say};
use crate::process::{self, Scratch};
use camino::{Utf8Path, Utf8PathBuf};
use pion::{RepoPath, git};
use serde_json::Value;
use std::fs;
use std::io::IsTerminal;
use std::process::{Command, ExitCode};

#[derive(clap::Args)]
pub struct Args {
    /// Trusted local branch, tag or commit. Its Cargo project will be indexed.
    #[arg(long, default_value = "HEAD")]
    base: String,
    /// Path to the workspace manifest
    #[arg(long, default_value = "Cargo.toml")]
    manifest_path: Utf8PathBuf,
    /// Directory for generated reports and indexes. Use a Git-ignored directory.
    #[arg(long, default_value = "target/pion/review")]
    output: Utf8PathBuf,
    /// Existing SCIP index of the exact base revision
    #[arg(long)]
    base_scip: Option<Utf8PathBuf>,
    /// Existing SCIP index of the current working tree
    #[arg(long)]
    scip: Option<Utf8PathBuf>,
    /// Architecture policy, relative to the workspace root at each revision
    #[arg(long)]
    policy: Option<String>,
    /// Verification manifest, relative to the workspace root at each revision
    #[arg(long)]
    checks: Option<String>,
    /// Reviewed responsibilities, relative to the workspace root at each revision
    #[arg(long)]
    responsibilities: Option<String>,
    /// Revision-bound embeddings for the current working tree only
    #[arg(long)]
    embeddings: Option<Utf8PathBuf>,
    /// API scenario directory, relative to the workspace root (repeatable)
    #[arg(long = "scenarios", value_name = "DIR")]
    scenarios: Vec<String>,
    /// Include up to N recent non-merge commits in the working-tree review
    #[arg(long, value_name="N",value_parser=clap::value_parser!(u32).range(1..=5000))]
    history: Option<u32>,
    /// Include untracked Rust sources in the standalone page
    #[arg(long)]
    include_untracked: bool,
    /// Skip generating the source-embedding HTML page
    #[arg(long)]
    json_only: bool,
    /// Exit 2 on a design regression or no comparable source-backed functions
    #[arg(long)]
    deny_regressions: bool,
    /// Timeout in seconds for each command
    #[arg(long,default_value_t=900,value_parser=clap::value_parser!(u64).range(1..=86400))]
    timeout: u64,
}

fn git() -> Command {
    let mut cmd = Command::new("git");
    cmd.args(["-c", "core.hooksPath=/dev/null"])
        .env("GIT_LFS_SKIP_SMUDGE", "1");
    cmd
}

struct Run<'a> {
    args: &'a Args,
    output: Utf8PathBuf,
    root: Utf8PathBuf,
    commit: String,
}

fn invoke(
    cmd: &mut Command,
    cwd: &Utf8Path,
    timeout: u64,
    gate: bool,
) -> Result<(Vec<u8>, bool), Failure> {
    invoke_live(cmd, cwd, timeout, gate, false)
}

/// Run a tool and, on a terminal, show its stderr as it goes. Without a
/// terminal its stderr stays in the error message.
fn invoke_live(
    cmd: &mut Command,
    cwd: &Utf8Path,
    timeout: u64,
    gate: bool,
    live: bool,
) -> Result<(Vec<u8>, bool), Failure> {
    cmd.current_dir(cwd)
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE");
    let result = if live && std::io::stderr().is_terminal() {
        process::capture_stdout(cmd, timeout)?
    } else {
        process::capture(cmd, None, timeout, false)?
    };
    if result.timed_out {
        return Err(format!("{cmd:?} timed out after {timeout}s").into());
    }
    if !(result.passed || gate && result.code == Some(2)) {
        return Err(format!(
            "{cmd:?} failed: {}",
            String::from_utf8_lossy(&result.stderr)
        )
        .into());
    }
    Ok((result.stdout, result.passed))
}

fn commit(repo: &Utf8Path, rev: &str, timeout: u64) -> Result<String, Failure> {
    git::Revision::parse(rev)?;
    let rev = format!("{rev}^{{commit}}");
    let (sha, _) = invoke(
        git().args(["rev-parse", "--verify", "--end-of-options", &rev]),
        repo,
        timeout,
        false,
    )?;
    Ok(String::from_utf8(sha)?.trim().to_owned())
}

fn add_input(
    cmd: &mut Command,
    root: &Utf8Path,
    baseline: bool,
    flag: &str,
    path: &str,
) -> Result<(), Failure> {
    let name = RepoPath::parse(path)?;
    let full = root.join(name.as_path());
    if !baseline || full.try_exists()? {
        cmd.arg(flag).arg(full);
    } else {
        say!("Base has no {path}. Omitting {flag} from the baseline.");
    }
    Ok(())
}

impl Run<'_> {
    fn pion(&self, action: &str, workspace: &Utf8Path) -> Result<Command, Failure> {
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.args(["pion", action]);
        if workspace != self.root {
            // The temporary checkout can have identical Cargo fingerprints.
            // Keep its build scripts out of the working tree's OUT_DIR, even
            // with a shared target directory or separate build directory.
            let target = workspace.join("target");
            cmd.env("CARGO_TARGET_DIR", &target)
                .env("CARGO_BUILD_BUILD_DIR", target);
        }
        Ok(cmd)
    }

    fn command(&self, cmd: &mut Command, cwd: &Utf8Path) -> Result<Vec<u8>, Failure> {
        Ok(invoke(cmd, cwd, self.args.timeout, false)?.0)
    }

    fn checkout(&self, temp: &Scratch) -> Result<Utf8PathBuf, Failure> {
        let repo = git::repository_root(&self.root)?.canonicalize_utf8()?;
        let base = temp.path()?.join("base");
        self.command(
            git()
                .args([
                    "clone",
                    "--local",
                    "--shared",
                    "--no-checkout",
                    "--quiet",
                    "--",
                ])
                .arg(&repo)
                .arg(&base),
            &repo,
        )?;
        self.command(
            git().args(["checkout", "--quiet", "--detach", &self.commit]),
            &base,
        )?;
        let workspace = base.join(self.root.strip_prefix(&repo)?);
        if !workspace.join("Cargo.toml").is_file() {
            return Err("the workspace manifest is missing at the base revision".into());
        }
        Ok(workspace)
    }

    fn index(
        &self,
        root: &Utf8Path,
        existing: Option<&Utf8Path>,
        name: &str,
    ) -> Result<Utf8PathBuf, Failure> {
        if let Some(path) = existing {
            return Ok(path.canonicalize_utf8()?);
        }
        let path = self.output.join(name);
        say!("Indexing {name} …");
        let mut index = self.pion("index", root)?;
        index.arg("--output").arg(&path);
        let (summary, _) = invoke_live(&mut index, root, self.args.timeout, false, true)?;
        say!("{}", String::from_utf8_lossy(&summary).trim_end());
        Ok(path)
    }

    fn inputs(
        &self,
        cmd: &mut Command,
        root: &Utf8Path,
        baseline: bool,
        design: bool,
    ) -> Result<(), Failure> {
        let a = self.args;
        let review = [
            ("--policy", &a.policy),
            ("--responsibilities", &a.responsibilities),
        ];
        let shared = [("--checks", &a.checks)];
        for (flag, path) in shared
            .into_iter()
            .chain(review.into_iter().filter(|_| design))
        {
            if let Some(path) = path {
                add_input(cmd, root, baseline, flag, path)?;
            }
        }
        for path in &a.scenarios {
            add_input(cmd, root, baseline, "--scenarios", path)?;
        }
        Ok(())
    }

    fn baseline(&self, root: &Utf8Path, scip: &Utf8Path) -> Result<(), Failure> {
        let mut cmd = self.pion("insights", root)?;
        cmd.args(["--format", "json", "--label", &self.commit])
            .arg("--scip")
            .arg(scip);
        self.inputs(&mut cmd, root, true, true)?;
        fs::write(
            self.output.join("before.json"),
            self.command(&mut cmd, root)?,
        )?;
        Ok(())
    }

    fn current(&self, action: &str, scip: &Utf8Path) -> Result<Command, Failure> {
        let mut cmd = self.pion(action, &self.root)?;
        cmd.arg("--scip")
            .arg(scip)
            .arg("--snapshot")
            .arg(self.output.join("before.json"))
            .args(["--label", "Working tree"]);
        if let Some(n) = self.args.history {
            cmd.arg("--history").arg(n.to_string());
        }
        if let Some(path) = &self.args.embeddings {
            cmd.arg("--embeddings").arg(path.canonicalize_utf8()?);
        }
        self.inputs(&mut cmd, &self.root, false, true)?;
        Ok(cmd)
    }

    fn report(&self, scip: &Utf8Path) -> Result<bool, Failure> {
        let mut cmd = self.current("insights", scip)?;
        cmd.args(["--format", "json", "--deny-regressions"]);
        let (data, passed) = invoke(&mut cmd, &self.root, self.args.timeout, true)?;
        let json: Value = serde_json::from_slice(&data)?;
        let delta = &json["quality"]["timeline"][1]["delta"];
        let changes = delta["changes"]
            .as_array()
            .ok_or("invalid insights report")?;
        let count = |direction: &str| {
            changes
                .iter()
                .filter(|v| v["direction"] == direction)
                .count()
        };
        if delta["comparable"] != true {
            say!(
                "Inconclusive design comparison. No matching function with source at both revisions."
            );
        }
        say!(
            "Compared {} functions. {} new cycle groups, {} lost test paths.",
            delta["compared"],
            delta["added_cycles"].as_array().map_or(0, Vec::len),
            delta["lost_tests"].as_array().map_or(0, Vec::len)
        );
        say!(
            "Design metrics: {} regressions, {} for review, {} improvements.",
            count("regression"),
            count("review"),
            count("improvement")
        );
        say!(
            "Unmatched functions: {} before, {} after.",
            delta["unmatched_before"],
            delta["unmatched_after"]
        );
        fs::write(self.output.join("insights.json"), data)?;
        Ok(passed)
    }

    fn preview(&self, scip: &Utf8Path) -> Result<(), Failure> {
        let mut cmd = self.pion("verify", &self.root)?;
        cmd.args(["--base", &self.commit, "--format", "json"])
            .arg("--scip")
            .arg(scip);
        self.inputs(&mut cmd, &self.root, false, false)?;
        let data = self.command(&mut cmd, &self.root)?;
        let json: Value = serde_json::from_slice(&data)?;
        let jobs = json["jobs"].as_array().ok_or("invalid verification plan")?;
        say!(
            "{} verification jobs planned. No checks executed.",
            jobs.len()
        );
        fs::write(self.output.join("verify.json"), data)?;
        fs::write(
            self.output.join("plan.json"),
            serde_json::to_vec_pretty(&json["plan"])?,
        )?;
        Ok(())
    }

    fn space(&self, scip: &Utf8Path, base: &Utf8Path) -> Result<(), Failure> {
        let mut cmd = self.current("space", scip)?;
        cmd.arg("--output")
            .arg(self.output.join("space.html"))
            .arg("--plan")
            .arg(self.output.join("plan.json"));
        if self.args.include_untracked {
            cmd.arg("--include-untracked");
        }
        // Space's additional 3D overlay is defined relative to HEAD.
        if self.commit == commit(&self.root, "HEAD", self.args.timeout)? {
            cmd.arg("--base-scip").arg(base);
        }
        self.command(&mut cmd, &self.root)?;
        Ok(())
    }
}

pub fn run(args: &Args) -> Result<ExitCode, Failure> {
    let root = Catalog::load(&args.manifest_path)?
        .workspace_root
        .canonicalize_utf8()?;
    let commit = commit(&root, &args.base, args.timeout)?;
    fs::create_dir_all(&args.output)?;
    let output = args.output.canonicalize_utf8()?;
    let run = Run {
        root,
        args,
        output,
        commit,
    };
    let passed = run.compare()?;
    say!("Reports: {}", run.output);
    Ok(if args.deny_regressions && !passed {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    })
}

impl Run<'_> {
    fn prepare_base(&self) -> Result<Utf8PathBuf, Failure> {
        let temp = Scratch::new()?;
        let root = self.checkout(&temp)?;
        let base = self.index(&root, self.args.base_scip.as_deref(), "base.scip")?;
        self.baseline(&root, &base)?;
        Ok(base)
    }

    fn compare(&self) -> Result<bool, Failure> {
        let base = self.prepare_base()?;
        let current = self.index(&self.root, self.args.scip.as_deref(), "index.scip")?;
        let result = self.report(&current)?;
        self.preview(&current)?;
        if !self.args.json_only {
            self.space(&current, &base)?;
        }
        Ok(result)
    }
}
