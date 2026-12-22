//! Deterministic verification. Derive Cargo scope before symbol narrowing,
//! then choose test executables where both index and target metadata agree.
mod cache;
mod execute;
mod job;
mod plan;
mod priority;
mod targets;
mod timing;
use crate::cli::{Failure, say};
use plan::Format;
pub use plan::{Options, Schedule};
use serde::Serialize;
use std::process::ExitCode;
use std::time::Instant;

pub fn run(schedule: Schedule, options: &Options, start: Instant) -> Result<ExitCode, Failure> {
    let execution = options
        .execute
        .then(|| execute::run(&schedule, options, start))
        .transpose()?;
    match options.format {
        Format::Json => {
            #[derive(Serialize)]
            struct Report<'a> {
                #[serde(flatten)]
                schedule: &'a Schedule,
                execution: &'a Option<execute::Report>,
            }
            say!(
                "{}",
                serde_json::to_string_pretty(&Report {
                    schedule: &schedule,
                    execution: &execution
                })?
            );
        }
        Format::Text => {
            say!(
                "{} changed files, {} build packages, {} verification jobs",
                schedule.changes.files().len(),
                schedule.build_packages.len(),
                schedule.jobs.len()
            );
            if schedule.workspace_fallback {
                say!("Uncovered inputs: workspace fallback, manual review required.");
            }
            print_jobs(&schedule, execution.as_ref());
            if let Some(r) = &execution {
                print_result(r);
            } else {
                say!("Preview only. Add --execute to run against the working tree.");
            }
        }
    }
    Ok(if execution.is_some_and(|r| !r.passed) {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    })
}

fn print_jobs(schedule: &Schedule, execution: Option<&execute::Report>) {
    if !schedule.deferred.is_empty() {
        say!(
            "Partial verification. {} jobs deferred.",
            schedule.deferred.len()
        );
    }
    for (i, job) in schedule.jobs.iter().enumerate() {
        if let Some(r) = execution.as_ref() {
            let result = &r.jobs[i];
            say!(
                "  {:?}  {} ms  {}",
                result.status,
                result.elapsed_ms,
                job.display()
            );
            if result.fallback {
                say!("    Retried the full package scope after a missing test name.");
            }
            if let Some(message) = &result.detail {
                say!("    {message}");
            }
        } else {
            say!("  {}", job.display());
        }
        if let Some(cost) = &job.timing {
            say!(
                "    Historical test time {:.1} ms from {} report(s), {} with failures",
                cost.mean_us as f64 / 1000.0,
                cost.samples,
                cost.failures
            );
        }
        if let Some(reason) = &job.priority {
            say!(
                "    Reference cosine {:.4}  {} -> {} / {}",
                reason.cosine,
                reason.changed,
                reason.package,
                reason.test
            );
        }
    }

    for job in &schedule.deferred {
        say!("  Deferred  {}", job.display());
    }
}

fn print_result(r: &execute::Report) {
    say!(
        "Planning {} ms, total {} ms, reused {} passes",
        r.planning_ms,
        r.elapsed_ms,
        r.reused
    );
    if r.audit_required {
        say!("Full audit unresolved. Run --audit-full before relying on a partial result.");
    }
    if let Some(time) = r.first_failure_ms {
        say!("First failed job at {time} ms");
    }
    if let Some(a) = &r.audit {
        say!(
            "Full audit: {} observed, {} failed, {} missed, {} unverified",
            a.observed,
            a.failed,
            a.missed.len(),
            a.unverified.len()
        );
        for name in &a.missed {
            say!("    Missed failure  {name}");
        }
        for name in &a.unverified {
            say!("    Unverified failure  {name}");
        }
    }
}
