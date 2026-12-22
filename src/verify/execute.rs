use super::cache::Cache;
use super::job::{Job, Kind};
use super::plan::{Options, Schedule};
use crate::cli::Failure;
use crate::process;
use pion::audit;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;
use std::time::Instant;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Status {
    Passed,
    Reused,
    Failed,
    Pending,
    Skipped,
    Timeout,
    Inconclusive,
}

#[derive(Serialize)]
pub(super) struct ResultRow {
    pub status: Status,
    pub elapsed_ms: u64,
    pub tests: Vec<String>,
    pub failures: Vec<String>,
    pub detail: Option<String>,
    pub fallback: bool,
}

impl ResultRow {
    fn new(status: Status) -> Self {
        Self {
            status,
            elapsed_ms: 0,
            tests: vec![],
            failures: vec![],
            detail: None,
            fallback: false,
        }
    }
    fn outcomes(&mut self, stdout: &str) {
        for outcome in audit::read_libtest(stdout) {
            let name = outcome.test;
            let qualified = format!("{}::{name}", outcome.package);
            if outcome.failed {
                self.failures.push(qualified.clone())
            }
            self.tests.push(qualified);
        }
        self.tests.sort();
        self.failures.sort();
    }
    fn passed(&self) -> bool {
        matches!(self.status, Status::Passed | Status::Reused)
    }
}

#[derive(Serialize)]
pub(super) struct Audit {
    pub observed: usize,
    pub failed: usize,
    pub missed: Vec<String>,
    /// Failures that might have belonged to an interrupted job, or to two
    /// binaries with identical names. These cannot establish a selection miss.
    pub unverified: Vec<String>,
}

#[derive(Serialize)]
pub(super) struct Report {
    pub passed: bool,
    pub complete: bool,
    pub audit_required: bool,
    pub jobs: Vec<ResultRow>,
    pub reused: usize,
    pub planning_ms: u64,
    pub elapsed_ms: u64,
    pub first_failure_ms: Option<u64>,
    pub audit: Option<Audit>,
}

fn ms(start: Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

pub(super) fn run(
    schedule: &Schedule,
    options: &Options,
    start: Instant,
) -> Result<Report, Failure> {
    let mut cache = Cache::open(schedule, options)?;
    let audit_required = cache.as_ref().is_some_and(Cache::needs_audit) && !options.audit_full;
    let mut report = Report {
        passed: !schedule.workspace_fallback && !audit_required,
        complete: false,
        audit_required,
        jobs: vec![],
        reused: 0,
        planning_ms: ms(start),
        elapsed_ms: 0,
        first_failure_ms: None,
        audit: None,
    };
    report.execute(schedule, options, start, cache.as_mut())?;
    report.complete = report.passed && schedule.deferred.is_empty();
    if let Some(cache) = cache {
        cache.finish(
            report.passed,
            report.audit.as_ref().map(|_| !report.audit_required),
        )?;
    }
    report.elapsed_ms = ms(start);
    Ok(report)
}

impl Report {
    fn execute(
        &mut self,
        schedule: &Schedule,
        options: &Options,
        start: Instant,
        mut cache: Option<&mut Cache>,
    ) -> Result<(), Failure> {
        for job in &schedule.jobs {
            if options.fail_fast && self.first_failure_ms.is_some() && job.kind != Kind::Audit {
                self.jobs.push(ResultRow::new(Status::Skipped));
                continue;
            }
            let job_start = Instant::now();
            let mut row = run_job(job, options, cache.as_deref_mut())?;
            row.elapsed_ms = ms(job_start);
            self.record(&schedule.jobs, job, row, start);
        }
        Ok(())
    }

    fn record(&mut self, jobs: &[Job], job: &Job, row: ResultRow, start: Instant) {
        if row.status == Status::Reused {
            self.reused += 1;
        }
        if !row.passed() {
            self.first_failure_ms.get_or_insert(ms(start));
            self.passed = false;
        }
        if job.kind == Kind::Audit {
            let audit = compare(jobs, &self.jobs, &row);
            self.audit_required =
                !row.passed() || !audit.missed.is_empty() || !audit.unverified.is_empty();
            self.passed &= !self.audit_required;
            self.audit = Some(audit);
        }
        self.jobs.push(row)
    }
}

fn counts<'a>(names: impl Iterator<Item = &'a String>) -> BTreeMap<&'a str, usize> {
    let mut counts = BTreeMap::new();
    for name in names {
        *counts.entry(name.as_str()).or_default() += 1;
    }
    counts
}

fn compare(jobs: &[Job], rows: &[ResultRow], full: &ResultRow) -> Audit {
    let tests = jobs
        .iter()
        .zip(rows)
        .filter(|(job, _)| job.kind == Kind::Test);
    let chosen = counts(tests.clone().flat_map(|(_, r)| &r.tests));
    let all = counts(full.tests.iter());
    let incomplete: Vec<_> = tests
        .filter(|(_, r)| !r.passed())
        .map(|(job, _)| job)
        .collect();
    let (unverified, missed) = full
        .failures
        .iter()
        .filter(|t| chosen.get(t.as_str()) < all.get(t.as_str()))
        .cloned()
        .partition(|s| {
            let name = s.split_once("::").map_or(s.as_str(), |(_, n)| n);
            chosen.contains_key(s.as_str())
                || incomplete
                    .iter()
                    .any(|j| j.expected.is_empty() || j.expected.iter().any(|e| e == name))
        });
    Audit {
        observed: full.tests.len(),
        failed: full.failures.len(),
        missed,
        unverified,
    }
}

fn observed(job: &Job, tests: &[String]) -> bool {
    if !job.witnesses.is_empty() {
        let observed: BTreeSet<_> = tests.iter().collect();
        if !job.witnesses.iter().all(|test| observed.contains(test)) {
            return false;
        }
    }
    let expected = &job.expected;
    if expected.is_empty() {
        return job.kind != Kind::Test || !tests.is_empty();
    }
    let ran: BTreeSet<_> = tests
        .iter()
        .filter_map(|s| s.split_once("::").map(|(_, n)| n))
        .collect();
    expected.iter().all(|name| ran.contains(name.as_str()))
}

fn run_job(
    job: &Job,
    options: &Options,
    mut cache: Option<&mut Cache>,
) -> Result<ResultRow, Failure> {
    let Some(program) = &job.program else {
        let mut row = ResultRow::new(Status::Pending);
        row.detail = Some("external verification is pending; supply --runner".into());
        return Ok(row);
    };
    let key = cache.as_ref().map(|c| c.key(job)).transpose()?.flatten();
    if let (Some(cache), Some(key)) = (&cache, &key)
        && let Some(tests) = cache.read(key)
        && observed(job, &tests)
    {
        let mut result = ResultRow::new(Status::Reused);
        result.tests = tests;
        return Ok(result);
    }
    let row = run_checked(job, program.as_str(), options.timeout)?;
    if row.status == Status::Passed
        && !row.fallback
        && let (Some(cache), Some(key)) = (cache.as_mut(), key)
    {
        cache.remember(key, &row.tests);
    }
    Ok(row)
}

fn run_checked(job: &Job, program: &str, timeout: u64) -> Result<ResultRow, Failure> {
    let mut row = invoke(program, &job.arguments, job.kind, timeout)?;
    if row.passed() && !observed(job, &row.tests) {
        if job.expected.is_empty() {
            row.status = Status::Inconclusive;
            row.detail = Some(
                if row.tests.is_empty() {
                    "no test outcomes observed for the selected scope"
                } else {
                    "an expected test was absent from its integration executable"
                }
                .into(),
            );
            return Ok(row);
        }
        // A stale index or a generated test name can make libtest exit 0
        // without running the test. Retry the whole package in that case.
        let mut args = job.arguments.clone();
        let limit = args
            .iter()
            .position(|a| matches!(a.as_str(), "--" | "--lib" | "--test" | "--bin"))
            .unwrap_or(args.len());
        args.truncate(limit);
        row = invoke(program, &args, job.kind, timeout)?;
        row.fallback = true;
        if row.passed() && !observed(job, &row.tests) {
            row.status = Status::Inconclusive;
            row.detail = Some(
                "selected names absent even in the package run; refresh the reference data".into(),
            );
        }
    }
    Ok(row)
}

fn invoke(program: &str, args: &[String], kind: Kind, timeout: u64) -> Result<ResultRow, Failure> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    if matches!(kind, Kind::Test | Kind::Audit) {
        cmd.env("CARGO_TERM_QUIET", "false")
            .env_remove("PION_SPACE_SMOKE_HTML");
    }
    let out =
        process::capture(&mut cmd, None, timeout, true).map_err(|e| format!("{program}: {e}"))?;
    Ok(outcome(kind, &out))
}

fn outcome(kind: Kind, out: &process::Output) -> ResultRow {
    let mut row = ResultRow::new(if out.timed_out {
        Status::Timeout
    } else if out.passed {
        Status::Passed
    } else {
        Status::Failed
    });
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if matches!(kind, Kind::Test | Kind::Audit) {
        row.outcomes(&stdout);
    }
    if kind == Kind::Audit && row.passed() && row.tests.is_empty() {
        row.status = Status::Inconclusive;
        row.detail = Some("no test outcomes observed during the full audit".into());
    } else if !row.passed() {
        let text = format!("{stdout}\n{stderr}");
        let tail = text.len().saturating_sub(4096);
        row.detail = Some(text[text.ceil_char_boundary(tail)..].to_owned());
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_and_ambiguous_cases_are_not_proven_misses() {
        let job = |name: &str| Job {
            kind: Kind::Test,
            program: None,
            arguments: vec![],
            expected: vec![name.to_owned()],
            witnesses: BTreeSet::new(),
            priority: None,
            timing: None,
        };
        let jobs = [job("ok"), job("later")];
        let mut ran = ResultRow::new(Status::Passed);
        ran.tests.push("bin::ok".into());
        let rows = [ran, ResultRow::new(Status::Skipped)];
        let mut all = ResultRow::new(Status::Failed);
        all.failures = vec!["bin::ok".into(), "bin::later".into(), "bin::miss".into()];
        all.tests = all.failures.clone();
        all.tests.push("bin::ok".into());
        let audit = compare(&jobs, &rows, &all);
        assert_eq!(audit.missed, ["bin::miss"]);
        assert_eq!(audit.unverified, ["bin::ok", "bin::later"]);
    }
}
