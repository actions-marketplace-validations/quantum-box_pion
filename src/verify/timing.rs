//! Use previous nextest observations for ordering and partial target hints.
//! History cannot satisfy an obligation or shrink the complete schedule.
use super::job::{Estimate, Job, Kind};
use crate::cli::Failure;
use camino::Utf8PathBuf;
use pion::audit::{self, Outcome};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct History(Vec<Report>);

// A candidate lookup must not rescan the entire suite for every test.
struct Report {
    cases: Vec<(Outcome, u64)>,
    by_name: BTreeMap<String, Vec<usize>>,
}

impl Report {
    fn named<'a>(&'a self, test: &str) -> impl Iterator<Item = &'a (Outcome, u64)> {
        self.by_name
            .get(test)
            .into_iter()
            .flatten()
            .map(|&i| &self.cases[i])
    }

    fn matching<'a>(&'a self, names: &'a [String]) -> impl Iterator<Item = &'a (Outcome, u64)> {
        let all = if names.is_empty() {
            self.cases.as_slice()
        } else {
            &[]
        };
        all.iter()
            .chain(names.iter().flat_map(|name| self.named(name)))
    }
}

struct Filter<'a> {
    names: &'a [String],
    packages: Vec<&'a str>,
    targets: Vec<&'a str>,
    bins: Vec<&'a str>,
    library: bool,
}

impl<'a> Filter<'a> {
    fn new(job: &'a Job) -> Self {
        let flags = |name: &str| {
            job.arguments
                .windows(2)
                .take_while(|pair| pair[0] != "--")
                .filter(move |pair| pair[0] == name)
                .map(|pair| pair[1].as_str())
                .collect::<Vec<_>>()
        };
        let packages = flags("--package");
        let targets = flags("--test");
        let bins = flags("--bin");
        let library = job.arguments.iter().any(|arg| arg == "--lib");
        Self {
            names: &job.expected,
            packages,
            targets,
            bins,
            library,
        }
    }

    fn matches(&self, case: &Outcome) -> bool {
        if !self.packages.is_empty() && !self.packages.contains(&case.package.as_str()) {
            return false;
        }
        if !self.library && self.targets.is_empty() && self.bins.is_empty() {
            return true;
        }
        match case.binary.as_deref() {
            None => self.library,
            Some(id) => {
                self.targets.contains(&id)
                    || id
                        .strip_prefix("bin/")
                        .is_some_and(|name| self.bins.contains(&name))
            }
        }
    }

    fn sample(&self, report: &Report) -> Option<(u64, bool)> {
        let mut elapsed = 0u64;
        let mut failed = false;
        let mut named = BTreeSet::new();
        for (case, duration) in report
            .matching(self.names)
            .filter(|(case, _)| self.matches(case))
        {
            named.insert(&case.test);
            elapsed = elapsed.saturating_add(*duration);
            failed |= case.failed;
        }
        (elapsed > 0 && self.names.iter().all(|n| named.contains(n))).then_some((elapsed, failed))
    }
}

impl History {
    pub(super) fn read(files: &[Utf8PathBuf]) -> Result<Self, Failure> {
        let mut records = Vec::new();
        for file in files {
            let cases: Vec<_> = audit::read_timed_junit(&std::fs::read_to_string(file)?)
                .into_iter()
                .filter_map(|(case, us)| Some((case, us?)))
                .collect();
            if cases.is_empty() {
                return Err(format!("no timed nextest cases in {file}").into());
            }
            let mut by_name = BTreeMap::<String, Vec<usize>>::new();
            for (i, (case, _)) in cases.iter().enumerate() {
                by_name.entry(case.test.clone()).or_default().push(i);
            }
            records.push(Report { cases, by_name });
        }
        Ok(Self(records))
    }

    /// Only a partial pass may use this hint. Require agreement among all
    /// observed instances, then resolve the ID against live Cargo metadata.
    pub(super) fn unique_binary(&self, package: &str, test: &str) -> Option<Option<&str>> {
        let observed: BTreeSet<_> = self
            .0
            .iter()
            .flat_map(|r| r.named(test))
            .filter(|(c, _)| c.package == package)
            .map(|(c, _)| c.binary.as_deref())
            .collect();
        (observed.len() == 1).then(|| *observed.first().unwrap())
    }

    pub(super) fn estimate(&self, job: &Job) -> Option<Estimate> {
        let filter = Filter::new(job);
        let mut total = 0u64;
        let mut failures = 0;
        let mut samples = 0;
        for report in &self.0 {
            if let Some((elapsed, failed)) = filter.sample(report) {
                samples += 1;
                total = total.saturating_add(elapsed);
                failures += u64::from(failed);
            }
        }
        Some(Estimate {
            mean_us: total.checked_div(samples)?,
            samples,
            failures,
        })
    }

    pub(super) fn order(&self, jobs: &mut [Job]) {
        if self.0.is_empty() {
            return;
        }
        for block in jobs.chunk_by_mut(|a, b| a.kind == b.kind) {
            if block.first().is_none_or(|j| j.kind != Kind::Test) {
                continue;
            }
            for job in &mut *block {
                job.timing = self.estimate(job);
            }
            // Approximate time per failure with Laplace smoothing. A stable
            // sort preserves reference priority on ties and on unseen jobs.
            block.sort_by(|a, b| match (a.timing, b.timing) {
                (Some(a), Some(b)) => {
                    let weight = |a: Estimate, b: Estimate| {
                        u128::from(a.mean_us)
                            * u128::from(a.samples + 2)
                            * u128::from(b.failures + 1)
                    };
                    weight(a, b).cmp(&weight(b, a))
                }
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (None, None) => Ordering::Equal,
            });
        }
    }
}
