//! Collect synchronous call nesting during a real Cargo test run. Probes are
//! injected only into private, disposable copies, never the user's workspace.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::process::ExitCode;

use camino::Utf8Path;
use clap::ValueEnum;
use pion::RepoPath;
use serde::{Deserialize, Serialize};

use crate::catalog::Catalog;
use crate::cli::{Failure, say};
use crate::experiment::{self, Options, Trial, fingerprint};
use crate::source;

#[derive(clap::Args)]
pub(super) struct Args {
    #[command(flatten)]
    options: Options,
    /// Summary or a report to pass to insights or space with --trace
    #[arg(long,value_enum,default_value_t=Format::Text)]
    format: Format,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Report {
    pub baseline_tests: usize,
    pub elapsed_ms: u64,
    pub skipped_routines: usize,
    pub skipped_files: Vec<RepoPath>,
    pub probes: Vec<Probe>,
    pub calls: Vec<Call>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Probe {
    pub path: RepoPath,
    pub fingerprint: String,
    pub line: u32,
    pub name: String,
    pub test: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Call {
    pub caller: Option<usize>,
    pub callee: usize,
    pub test: Option<usize>,
    pub hits: u64,
    #[serde(default)]
    pub via_command: bool,
}

pub fn run(args: &Args) -> Result<ExitCode, Failure> {
    let catalog = Catalog::load(&args.options.manifest_path)?;
    let root = &catalog.workspace_root;
    let files = experiment::paths(root, args.options.include_untracked)?;
    let trial = Trial::new(root, files.clone(), args.options.timeout)?;
    let baseline = trial.run(|_| Ok(()))?;
    baseline.require_pass("the unmodified workspace")?;
    let events = trial.output().join("events");
    fs::File::create(&events)?;
    // There must be exactly one thread-local recorder per process. Embedding
    // it separately in lib.rs and main.rs loses the caller at crate boundaries.
    let helper = trial.output().join("observer");
    fs::create_dir_all(helper.join("src"))?;
    fs::write(
        helper.join("Cargo.toml"),
        "[package]\nname='pion_run_observer'\nversion='0.0.0'\nedition='2021'\n[workspace]\n",
    )?;
    let origin = format!("PION_TRACE_ORIGIN_{}", fingerprint(trial.output().as_str()));
    fs::write(
        helper.join("src/lib.rs"),
        include_str!("trace/probe.rs.txt")
            .replace("__PION_ORIGIN__", &origin)
            .replace("__PION_EVENTS__", &format!("{events:?}")),
    )?;
    let mut report = Report {
        baseline_tests: baseline.tests.len(),
        elapsed_ms: 0,
        skipped_routines: 0,
        skipped_files: vec![],
        probes: vec![],
        calls: vec![],
    };
    let measured =
        trial.with_probe(|work| instrument(&catalog, work, &helper, &files, &mut report))?;
    measured.require_pass("the instrumented workspace")?;
    if measured.tests != baseline.tests {
        return Err("test inventory changed under instrumentation".into());
    }
    report.elapsed_ms = measured.elapsed_ms;
    report.calls = aggregate(
        BufReader::new(fs::File::open(&events)?),
        report.probes.len(),
    )?;
    // Printing can terminate the process early if a pipe reader closes.
    drop(trial);
    if report.calls.is_empty() {
        return Err(
            "no probe was reached by the tests; check for skipped or asynchronous targets".into(),
        );
    }
    match args.format {
        Format::Json => say!("{}", serde_json::to_string_pretty(&report)?),
        Format::Text => {
            say!(
                "{} passing tests, {} probes, {} skipped routines, {} unparsed files",
                report.baseline_tests,
                report.probes.len(),
                report.skipped_routines,
                report.skipped_files.len()
            );
            say!("Synchronous observations and test binary launches");
            let label = |i: usize| {
                let p = &report.probes[i];
                format!("{}:{} {}", p.path, p.line, p.name)
            };
            for call in &report.calls {
                let caller = call.caller.map(label).unwrap_or_else(|| "(entry)".into());
                let test = call
                    .test
                    .map(label)
                    .unwrap_or_else(|| "unattributed".into());
                say!(
                    "  {} {} {}  {}x  {}",
                    caller,
                    if call.via_command { "-CLI->" } else { "->" },
                    label(call.callee),
                    call.hits,
                    test
                );
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn instrument(
    catalog: &Catalog,
    work: &Utf8Path,
    helper: &Utf8Path,
    files: &[RepoPath],
    report: &mut Report,
) -> Result<(), Failure> {
    let roots: BTreeSet<_> = catalog
        .packages
        .iter()
        .flat_map(|p| &p.targets)
        .filter(|t| !t.kind.iter().any(|k| k == "custom-build"))
        .filter_map(|t| catalog.relative(&t.src_path))
        .collect();
    let root = &catalog.workspace_root;
    for pkg in &catalog.packages {
        let path = work.join(pkg.manifest_path.strip_prefix(root)?);
        let mut manifest = fs::read_to_string(&path)?;
        manifest.push_str(&format!(
            "\n[dependencies.pion_run_observer]\npath = {helper:?}\n"
        ));
        fs::write(path, manifest)?;
    }
    for (path, package) in catalog.sources(files) {
        let copied = work.join(path.as_path());
        let mut text = fs::read_to_string(&copied)?;
        let Ok(info) = source::parse(path, &text, package, root) else {
            report.skipped_files.push(path.clone());
            continue;
        };
        let hash = fingerprint(&text);
        let mut edits = Vec::new();
        let binaries = package
            .targets
            .iter()
            .filter(|t| t.kind.iter().any(|k| k == "bin"))
            .map(|target| {
                format!(
                    "option_env!({:?})",
                    format!("CARGO_BIN_EXE_{}", target.name)
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        for command in info.commands {
            edits.push((command.start, "crate::__pion_runtime::command(".into()));
            edits.push((command.end, format!(",&[{binaries}])")));
        }
        for routine in info.routines {
            let Some(offset) = routine
                .probe
                .filter(|&at| at > 0 && text.as_bytes().get(at - 1) == Some(&b'{'))
            else {
                report.skipped_routines += 1;
                continue;
            };
            let main = routine.name == "main" && roots.contains(path);
            report.probes.push(Probe {
                path: path.clone(),
                fingerprint: hash.clone(),
                line: routine.line,
                name: routine.name,
                test: routine.test,
            });
            // Probe numbers in the scratch log start at 1. Zero means that
            // there was no instrumented caller or test on this thread.
            let n = report.probes.len();
            let stmt = format!(
                " let _pion_frame_{n}=crate::__pion_runtime::enter({n},{},{main}); ",
                routine.test
            );
            edits.push((offset, stmt));
        }
        if edits.is_empty() && !roots.contains(path) {
            continue;
        }
        edits.sort_by_key(|e| std::cmp::Reverse(e.0));
        for (offset, stmt) in edits {
            text.insert_str(offset, &stmt);
        }
        if roots.contains(path) {
            text.push_str("\n#[allow(unused_extern_crates)] extern crate pion_run_observer as __pion_runtime;\n");
        }
        fs::write(copied, text)?;
    }
    if report.probes.is_empty() {
        return Err("no synchronous Rust functions found to trace".into());
    }
    Ok(())
}

fn aggregate(reader: impl BufRead, size: usize) -> Result<Vec<Call>, Failure> {
    let mut rows = BTreeMap::<_, u64>::new();
    for row in reader.lines() {
        let row = row?;
        let mut parts = row.split_whitespace();
        let mut next = || parts.next().ok_or("incomplete trace event");
        let caller = next()?.parse::<usize>()?;
        let callee = next()?.parse::<usize>()?;
        let test = next()?.parse::<usize>()?;
        let hits = next()?.parse::<u64>()?;
        let via_command = match next()? {
            "0" => false,
            "1" if caller != 0 && test != 0 => true,
            _ => return Err("invalid trace command flag".into()),
        };
        if parts.next().is_some()
            || caller > size
            || test > size
            || callee == 0
            || callee > size
            || hits == 0
        {
            return Err("invalid trace event".into());
        }
        let value = rows.entry((caller, callee, test, via_command)).or_default();
        *value = value.checked_add(hits).ok_or("trace count overflow")?;
    }
    Ok(rows
        .into_iter()
        .map(|((caller, callee, test, via_command), hits)| Call {
            via_command,
            caller: caller.checked_sub(1),
            callee: callee - 1,
            test: test.checked_sub(1),
            hits,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn combines_threads_without_fabricating_a_caller() {
        let entries = b"0 1 0 1 0\n1 2 1 2 0\n1 2 1 3 0\n";
        let calls = aggregate(&entries[..], 2).unwrap();
        assert_eq!(calls[0].caller, None);
        assert_eq!(calls[0].test, None);
        assert_eq!(calls[1].hits, 5);
        assert_eq!(calls[1].test, Some(0));
        assert!(aggregate(&entries[..], 1).is_err());
        assert!(aggregate(&b"1 0 1 9 0\n"[..], 2).is_err());
    }
}
