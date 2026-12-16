//! Reuse the exact same CLI and exit criteria as a human reviewer. All
//! indexing, Cargo and Git activity happens in the disposable tree.
use super::options::Args;
use crate::cli::Failure;
use crate::experiment::Trial;
use crate::process;
use camino::{Utf8Path, Utf8PathBuf};
use serde_json::Value;
use std::process::Command;

pub struct Checkout<'a> {
    args: &'a Args,
    pub work: Utf8PathBuf,
    out: &'a Utf8Path,
    index: Utf8PathBuf,
    timeout: u64,
}

impl<'a> Checkout<'a> {
    pub fn new(args: &'a Args, trial: &'a Trial, n: u32) -> Result<Self, Failure> {
        let work = trial.checkout(n)?.canonicalize_utf8()?;
        let c = Self {
            args,
            work,
            out: trial.output(),
            index: trial.output().join(format!("{n}.scip")),
            timeout: args.trial.timeout,
        };
        if !c.work.join("Cargo.lock").exists() {
            c.run(Command::new("cargo").args(["generate-lockfile", "--offline"]))?;
        }
        c.git(&["init", "-q"])?;
        c.git(&["add", "-f", "--", "."])?;
        c.git(&[
            "-c",
            "user.name=Pion",
            "-c",
            "user.email=pion@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Inputs",
        ])?;
        Ok(c)
    }

    fn capture(&self, cmd: &mut Command) -> Result<process::Output, Failure> {
        cmd.current_dir(&self.work)
            .env("CARGO_TARGET_DIR", self.out.join("build"))
            .env("CARGO_NET_OFFLINE", "true")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("PION_SPACE_SMOKE_HTML");
        let result = process::capture(cmd, None, self.timeout, false)?;
        if result.timed_out {
            return Err(format!("tool timed out after {} seconds", self.timeout).into());
        }
        Ok(result)
    }

    fn run(&self, cmd: &mut Command) -> Result<Vec<u8>, Failure> {
        let result = self.capture(cmd)?;
        if !result.passed {
            return Err(format!(
                "{}: {}",
                cmd.get_program().to_string_lossy(),
                String::from_utf8_lossy(&result.stderr)
                    .chars()
                    .take(1500)
                    .collect::<String>()
            )
            .into());
        }
        Ok(result.stdout)
    }

    fn git(&self, args: &[&str]) -> Result<Vec<u8>, Failure> {
        self.run(
            Command::new("git")
                .args([
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "core.autocrlf=false",
                ])
                .args(args),
        )
    }

    pub fn patch(&self) -> Result<Vec<u8>, Failure> {
        if !self
            .git(&["ls-files", "--others", "--exclude-standard", "-z"])?
            .is_empty()
        {
            return Err("unexpected new files in candidate checkout".into());
        }
        self.git(&[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "HEAD",
            "--",
        ])
    }

    fn command(&self, action: &str, index: &Utf8Path) -> Result<Command, Failure> {
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.args(["pion", action, "--format", "json", "--scip"])
            .arg(index);
        if let Some(checks) = &self.args.checks {
            cmd.arg("--checks").arg(checks);
        }
        for path in &self.args.scenarios {
            cmd.arg("--scenarios").arg(path);
        }
        Ok(cmd)
    }

    pub fn review(&self, baseline: Option<&Utf8Path>) -> Result<Value, Failure> {
        self.run(
            Command::new(std::env::current_exe()?)
                .args(["pion", "index", "--output"])
                .arg(&self.index),
        )?;
        let mut cmd = self.command("insights", &self.index)?;
        if let Some(path) = &self.args.policy {
            cmd.arg("--policy").arg(path);
        }
        if let Some(path) = &self.args.responsibilities {
            cmd.arg("--responsibilities").arg(path);
        }
        if let Some(base) = baseline {
            cmd.arg("--snapshot").arg(base).arg("--deny-regressions");
        }
        let output = self.capture(&mut cmd)?;
        review_result(output)
    }

    /// Reject a failing edit against the original graph before paying for
    /// another index. A pass here never replaces the fresh final review.
    pub fn preflight(&self) -> Result<(), Failure> {
        let mut cmd = self.command("verify", &self.out.join("0.scip"))?;
        cmd.args([
            "--base",
            "HEAD",
            "--scip-revision",
            "base",
            "--stage",
            "test",
            "--execute",
            "--fail-fast",
            "--timeout",
        ])
        .arg(self.timeout.to_string());
        verification_result(self.capture(&mut cmd)?).map(drop)
    }

    pub fn verify(&self) -> Result<Vec<String>, Failure> {
        let mut cmd = self.command("verify", &self.index)?;
        cmd.args(["--base", "HEAD", "--execute", "--audit-full", "--timeout"])
            .arg(self.timeout.to_string());
        if let Some(runner) = &self.args.runner {
            cmd.arg("--runner").arg(if runner.is_file() {
                runner.canonicalize_utf8()?
            } else {
                runner.clone()
            });
        }
        let report = verification_result(self.capture(&mut cmd)?)?;
        audit_inventory(&report)
    }
}

fn audit_inventory(report: &Value) -> Result<Vec<String>, Failure> {
    if report["execution"]["complete"] != true || report["execution"]["audit"].is_null() {
        return Err("incomplete verification or missing full audit".into());
    }
    let jobs = report["execution"]["jobs"]
        .as_array()
        .ok_or("missing verification results")?;
    let full = jobs.last().ok_or("missing full audit")?;
    let tests: Vec<String> = serde_json::from_value(full["tests"].clone())?;
    if tests.is_empty() {
        return Err("no observed tests in full audit".into());
    }
    Ok(tests)
}

fn review_result(output: process::Output) -> Result<Value, Failure> {
    if !output.passed {
        let report: Value = serde_json::from_slice(&output.stdout)
            .map_err(|_| format!("review failed: {}", String::from_utf8_lossy(&output.stderr)))?;
        let delta = &report["quality"]["timeline"][1]["delta"];
        if delta["comparable"] != true {
            return Err(
                "inconclusive design comparison: no matching source-backed functions".into(),
            );
        }
        let metrics: Vec<_> = delta["changes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["direction"] == "regression")
            .take(5)
            .map(|c| &c["metric"])
            .collect();
        return Err(format!(
            "design regression: {} new cycles, {} lost test paths, metrics {metrics:?}",
            delta["added_cycles"].as_array().map_or(0, Vec::len),
            delta["lost_tests"].as_array().map_or(0, Vec::len)
        )
        .into());
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn verification_result(output: process::Output) -> Result<Value, Failure> {
    let report: Value = serde_json::from_slice(&output.stdout).map_err(|_| {
        format!(
            "verification failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    })?;
    let execution = &report["execution"];
    let jobs = execution["jobs"]
        .as_array()
        .ok_or("verification did not run")?;
    if !output.passed || execution["passed"] != true {
        let problems: Vec<_> = jobs
            .iter()
            .enumerate()
            .filter(|(_, r)| r["status"] != "passed")
            .map(|(i, r)| (&report["jobs"][i]["kind"], &r["status"], &r["failures"]))
            .collect();
        return Err(format!("verification failed: {problems:?}").into());
    }
    Ok(report)
}
