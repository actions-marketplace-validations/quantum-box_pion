//! Experiments run in disposable copies of the Git working tree. Cargo's
//! output directory is shared between trials, the source directory is not.
//! This isolates edits, not the effects of running an untrusted test suite.
use std::fs;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use camino::{Utf8Path, Utf8PathBuf};
use pion::{RepoPath, audit};
use serde::{Deserialize, Serialize};

use crate::cli::Failure;

#[derive(clap::Args)]
pub(super) struct Options {
    /// Path to the workspace Cargo.toml
    #[arg(long, default_value = "Cargo.toml")]
    pub manifest_path: Utf8PathBuf,
    /// Include Git-visible untracked files in the experiment
    #[arg(long)]
    pub include_untracked: bool,
    /// Time limit for each Cargo invocation, including compilation
    #[arg(long,default_value_t=300,value_parser=clap::value_parser!(u64).range(1..=86400))]
    pub timeout: u64,
}

pub(super) fn paths(root: &Utf8Path, untracked: bool) -> Result<Vec<RepoPath>, Failure> {
    let mut cmd = Command::new("git");
    cmd.current_dir(root).args(["ls-files", "-z", "--cached"]);
    if untracked {
        cmd.args(["--others", "--exclude-standard"]);
    }
    let output = cmd.output()?;
    if !output.status.success() {
        return Err(format!("git ls-files: {}", String::from_utf8_lossy(&output.stderr)).into());
    }
    let mut files = Vec::new();
    for name in std::str::from_utf8(&output.stdout)?.split_terminator('\0') {
        let path = RepoPath::parse(name)?;
        let file = root.join(path.as_path());
        if !file.try_exists()? {
            continue;
        }
        let metadata = file.symlink_metadata()?;
        if !metadata.is_file() || file.canonicalize_utf8()? != file {
            return Err(format!("cannot copy symlink, external path or submodule {path}").into());
        }
        files.push(path);
    }
    files.sort();
    files.dedup();
    Ok(files)
}

/// A source-change check, not a cryptographic signature.
pub(super) fn fingerprint(source: &str) -> String {
    let value = source.bytes().fold(0xcbf29ce484222325u64, |hash, b| {
        (hash ^ u64::from(b)).wrapping_mul(0x100000001b3)
    });
    format!("{value:016x}")
}

pub(super) struct Trial {
    dir: Utf8PathBuf,
    files: Vec<RepoPath>,
    timeout: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Status {
    Passed,
    Failed,
    BuildError,
    Timeout,
    Inconclusive,
}

pub(super) struct Run {
    pub status: Status,
    pub tests: Vec<String>,
    pub failed: Vec<String>,
    pub elapsed_ms: u64,
    detail: String,
}

impl Run {
    pub fn require_pass(&self, phase: &str) -> Result<(), Failure> {
        if self.status != Status::Passed || self.tests.is_empty() {
            return Err(format!(
                "{phase} requires passing tests (observed {}, {:?})\n{}",
                self.tests.len(),
                self.status,
                self.detail
            )
            .into());
        }
        Ok(())
    }
}

impl Trial {
    pub fn new(root: &Utf8Path, files: Vec<RepoPath>, timeout: u64) -> Result<Self, Failure> {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let name = format!("pion-trial-{}-{nonce}", std::process::id());
        let dir = Utf8PathBuf::from_path_buf(std::env::temp_dir().join(name))
            .map_err(|_| "non-UTF-8 temp directory")?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir)?;
        let trial = Self {
            dir,
            files,
            timeout: Duration::from_secs(timeout),
        };
        trial.copy(root, &trial.dir.join("snapshot"))?;
        if !trial.dir.join("snapshot/Cargo.toml").is_file() {
            return Err(
                "snapshot has no root manifest; add it to Git or use --include-untracked".into(),
            );
        }
        Ok(trial)
    }

    pub fn output(&self) -> &Utf8Path {
        &self.dir
    }

    /// Fresh checkout for a tool that needs to compare its own edits to the
    /// original inputs. The immutable snapshot is never used as a build tree.
    pub fn checkout(&self, number: u32) -> Result<Utf8PathBuf, Failure> {
        let work = self.dir.join(format!("candidate-{number}"));
        self.copy(&self.dir.join("snapshot"), &work)?;
        Ok(work)
    }

    fn copy(&self, root: &Utf8Path, dest: &Utf8Path) -> Result<(), Failure> {
        for file in &self.files {
            let copy = dest.join(file.as_path());
            fs::create_dir_all(copy.parent().unwrap())?;
            fs::copy(root.join(file.as_path()), &copy)?;
            // Some copy implementations preserve mtime. A pristine file
            // restored after a killed mutation must invalidate Cargo's cache.
            fs::File::open(copy)?.set_modified(SystemTime::now())?;
        }
        Ok(())
    }

    pub fn run(&self, edit: impl FnOnce(&Utf8Path) -> Result<(), Failure>) -> Result<Run, Failure> {
        self.cargo_test(edit, true)
    }

    // The measured trace adds one local path dependency. Only its disposable
    // Cargo.lock can change, and Cargo is still offline for this run.
    pub fn with_probe(
        &self,
        edit: impl FnOnce(&Utf8Path) -> Result<(), Failure>,
    ) -> Result<Run, Failure> {
        self.cargo_test(edit, false)
    }

    fn cargo_test(
        &self,
        edit: impl FnOnce(&Utf8Path) -> Result<(), Failure>,
        locked: bool,
    ) -> Result<Run, Failure> {
        let work = self.dir.join("workspace");
        if work.try_exists()? {
            fs::remove_dir_all(&work)?;
        }
        self.copy(&self.dir.join("snapshot"), &work)?;
        edit(&work)?;
        let log = self.dir.join("cargo.log");
        let out = fs::File::create(&log)?;
        let mut cmd = Command::new("cargo");
        cmd.current_dir(&work)
            .args([
                "test",
                "--workspace",
                "--no-fail-fast",
                "--offline",
                "--color",
                "never",
            ])
            .env("CARGO_TARGET_DIR", self.dir.join("build"))
            .env("CARGO_TERM_QUIET", "false")
            .env_remove("PION_SPACE_SMOKE_HTML")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .stdin(Stdio::null())
            .stdout(out.try_clone()?)
            .stderr(out);
        if locked && work.join("Cargo.lock").is_file() {
            cmd.arg("--locked");
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let start = Instant::now();
        let exit = wait_for_trial(cmd.spawn()?, start, self.timeout)?;
        let text = fs::read(&log)?;
        let text = String::from_utf8_lossy(&text);
        let mut tests = Vec::new();
        let mut failed = Vec::new();
        for outcome in audit::read_libtest(&text) {
            let name = format!("{}::{}", outcome.package, outcome.test);
            if outcome.failed {
                failed.push(name.clone());
            }
            tests.push(name);
        }
        tests.sort();
        failed.sort();
        let status = match exit {
            None => Status::Timeout,
            Some(s) if s.success() && failed.is_empty() => Status::Passed,
            _ if text.contains("could not compile") => Status::BuildError,
            _ if !failed.is_empty() && text.contains("test result: FAILED") => Status::Failed,
            _ => Status::Inconclusive,
        };
        Ok(Run {
            status,
            tests,
            failed,
            elapsed_ms: start.elapsed().as_millis() as u64,
            detail: text
                .lines()
                .rev()
                .take(9)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n"),
        })
    }
}

pub(super) fn wait_for_trial(
    mut child: Child,
    start: Instant,
    timeout: Duration,
) -> std::io::Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if start.elapsed() >= timeout {
            // Cargo leads a private group. End option parsing before the
            // negative group ID so procps kill also stops the test binaries.
            #[cfg(unix)]
            let _ = Command::new("/bin/kill")
                .args(["-KILL", "--", &format!("-{}", child.id())])
                .status();
            #[cfg(windows)]
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &child.id().to_string()])
                .status();
            let _ = child.kill();
            child.wait()?;
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[cfg(unix)]
#[test]
fn timeout_stops_other_processes_in_the_trial_group() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};

    // Put two direct children in the same group so we can reap both and
    // distinguish group termination from just killing the leader.
    let leader = Command::new("sleep")
        .arg("5")
        .process_group(0)
        .spawn()
        .unwrap();
    let mut worker = Command::new("sleep")
        .arg("5")
        .process_group(leader.id().try_into().unwrap())
        .spawn()
        .unwrap();
    let exit = wait_for_trial(leader, Instant::now(), Duration::ZERO).unwrap();
    assert!(exit.is_none());
    assert_eq!(worker.wait().unwrap().signal(), Some(9));
}
