//! A rustc wrapper that records which definition refers to which.
//!
//! Set as `RUSTC_WORKSPACE_WRAPPER`, it compiles each workspace crate exactly
//! as rustc would and, once the crate has type-checked, writes the crate's
//! definitions and the references between them to `$PION_REFS_DIR`. cargo
//! only recompiles what changed, so the records stay current at the cost of
//! the compile that happens anyway.

#![feature(rustc_private)]

extern crate rustc_driver;
extern crate rustc_hir;
extern crate rustc_interface;
extern crate rustc_middle;
extern crate rustc_span;

mod record;

use std::process::ExitCode;

use rustc_driver::{Callbacks, Compilation};
use rustc_interface::interface::Compiler;
use rustc_middle::ty::TyCtxt;

struct Recorder {
    suffix: String,
    marker: Option<std::path::PathBuf>,
}

impl Callbacks for Recorder {
    fn after_analysis<'tcx>(&mut self, _compiler: &Compiler, tcx: TyCtxt<'tcx>) -> Compilation {
        if let Some(directory) = std::env::var_os("PION_REFS_DIR") {
            // Recording must never break the build it rides on: neither an
            // I/O error nor a panic inside the compiler's own queries.
            let written = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                record::write(tcx, directory.as_ref(), &self.suffix)
            }));
            match written {
                Ok(Ok(())) => {
                    if let Some(marker) = &self.marker {
                        let _ = std::fs::remove_file(marker);
                    }
                    return Compilation::Continue;
                }
                Ok(Err(error)) => eprintln!("pion-rustc: could not write references: {error}"),
                Err(_) => eprintln!(
                    "pion-rustc: recording references panicked for crate `{}`; no record was written",
                    tcx.crate_name(rustc_hir::def_id::LOCAL_CRATE)
                ),
            }
            mark_failed(self.marker.as_deref());
        }
        Compilation::Continue
    }
}

/// Set for the process that compiles and records.
const INNER: &str = "PION_RUSTC_INNER";

fn main() -> ExitCode {
    // cargo calls a workspace wrapper as `<wrapper> <rustc> <args…>`.
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let suffix = unit_suffix(&arguments);
    let marker = failure_marker(&arguments, &suffix);
    if std::env::var_os(INNER).is_some() {
        return rustc_driver::catch_with_exit_code(|| {
            rustc_driver::run_compiler(&arguments, &mut Recorder { suffix, marker })
        });
    }

    // Compile and record in a child process, and hold back what it prints.
    // If it fails for any reason, a real compile error or a fault in the
    // recorder, run the untouched rustc instead and let that speak: the
    // build then behaves exactly as it would without this wrapper.
    let recorded = std::env::current_exe().and_then(|wrapper| {
        std::process::Command::new(wrapper)
            .args(&arguments)
            .env(INNER, "1")
            .output()
    });
    if let Ok(output) = &recorded
        && output.status.success()
    {
        use std::io::Write as _;
        let _ = std::io::stdout().write_all(&output.stdout);
        let _ = std::io::stderr().write_all(&output.stderr);
        // A successful build may still have failed to record references.
        // Only the recording callback can clear that unit's marker.
        return ExitCode::SUCCESS;
    }
    let Some((rustc, rest)) = arguments.split_first() else {
        eprintln!("pion-rustc: expected `<rustc> <args…>`");
        return ExitCode::FAILURE;
    };
    match std::process::Command::new(rustc).args(rest).status() {
        Ok(status) if status.success() => {
            // The crate compiles, so the recorder is what failed. Leave a
            // marker: whoever reads the records must know this crate's are
            // missing or stale, and not take silence for "nothing refers".
            mark_failed(marker.as_deref());
            ExitCode::SUCCESS
        }
        Ok(status) => ExitCode::from(u8::try_from(status.code().unwrap_or(1)).unwrap_or(1)),
        Err(error) => {
            eprintln!("pion-rustc: could not run `{rustc}`: {error}");
            ExitCode::FAILURE
        }
    }
}

fn mark_failed(marker: Option<&std::path::Path>) {
    if let Some(marker) = marker {
        let package = std::env::var("CARGO_PKG_NAME").unwrap_or_default();
        if let Some(directory) = marker.parent() {
            let _ = std::fs::create_dir_all(directory);
        }
        if let Err(error) = std::fs::write(marker, package) {
            eprintln!("pion-rustc: could not mark recording failure: {error}");
        }
    }
}

/// Cargo gives separate compilation units distinct metadata even when the
/// crate name and --test flag are identical (e.g. tests/x.rs and benches/x.rs).
/// Use that same discriminator for records and failure markers. A direct
/// rustc invocation without a Cargo hash retains the original file name.
fn unit_suffix(arguments: &[String]) -> String {
    let mut args = arguments.iter();
    while let Some(arg) = args.next() {
        let option = match arg.as_str() {
            "-C" | "--codegen" => args.next().map(String::as_str),
            other => other
                .strip_prefix("-C")
                .or_else(|| other.strip_prefix("--codegen=")),
        };
        if let Some(tag) = option.and_then(|value| value.strip_prefix("metadata="))
            && !tag.is_empty()
            && tag.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return format!("-{tag}");
        }
    }
    String::new()
}

/// Record a failed compilation unit only when writing references for a named crate.
fn failure_marker(arguments: &[String], suffix: &str) -> Option<std::path::PathBuf> {
    let directory = std::env::var_os("PION_REFS_DIR")?;
    let name = arguments
        .iter()
        .position(|argument| argument == "--crate-name")
        .and_then(|index| arguments.get(index + 1))?;
    let kind = if arguments.iter().any(|argument| argument == "--test") {
        "test"
    } else {
        "build"
    };
    Some(std::path::Path::new(&directory).join(format!("{name}{suffix}.{kind}.failed")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_named_test_and_bench_have_distinct_stable_record_suffixes() {
        let suffix = |args: &str| {
            unit_suffix(
                &args
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
            )
        };
        let test = suffix("--crate-name cell --test -C metadata=1b2a");
        let bench = suffix("--crate-name cell --test -C metadata=cc34");
        assert_ne!(test, bench);
        assert_eq!(test, "-1b2a");
        assert_eq!(test, suffix("-Copt-level=1 -Cmetadata=1b2a"));
        assert_eq!(test, suffix("--codegen=metadata=1b2a"));
        assert_eq!(suffix("--crate-name cell"), "");
        assert_eq!(suffix("-C metadata=../other"), "");
    }
}
