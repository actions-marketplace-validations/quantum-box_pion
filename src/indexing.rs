//! Index reuse has the same opt-in context and input boundary as verification.
//! Keep the diagnostic log with the index, including on cache hits.
use crate::cli::Failure;
use crate::reuse::{State, version};
use camino::Utf8Path;
use pion::git;
use sha2::{Digest, Sha256};
use std::fs;
use std::process::{Command, Stdio};

struct Saved {
    state: State,
    key: String,
}

fn digest(index: &[u8], log: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update((index.len() as u64).to_le_bytes());
    hash.update(index);
    hash.update(log);
    format!("{:x}", hash.finalize())
}

impl Saved {
    fn new(workspace: &Utf8Path, dir: &Utf8Path, context: &str) -> Result<Self, Failure> {
        let root = git::repository_root(workspace)?.canonicalize_utf8()?;
        let state = State::new(&root, dir, context)?;
        let mut hash = Sha256::new();
        serde_json::to_writer(&mut hash, &("scip", workspace))?;
        version(&mut hash, "rust-analyzer", &["--version"])?;
        let key = format!("{:x}", hash.finalize());
        Ok(Self { state, key })
    }

    fn read(&self) -> Option<(Vec<u8>, Vec<u8>)> {
        let path = |ext: &str| self.state.dir.join(format!("{}.{ext}", self.key));
        let checksum = fs::read_to_string(path("sha256")).ok()?;
        let index = fs::read(path("scip")).ok()?;
        let log = fs::read(path("log")).ok()?;
        (digest(&index, &log) == checksum).then_some((index, log))
    }

    fn restore(&self, path: &Utf8Path, log: &Utf8Path) -> Result<bool, Failure> {
        let Some((index, diagnostics)) = self.read() else {
            return Ok(false);
        };
        fs::write(path, index)?;
        fs::write(log, diagnostics)?;
        self.state.check()?;
        Ok(true)
    }

    fn write(&self, index: &Utf8Path, log: &[u8]) -> Result<(), Failure> {
        let index = fs::read(index)?;
        self.state.check()?;
        self.state.write(&format!("{}.scip", self.key), &index)?;
        self.state.write(&format!("{}.log", self.key), log)?;
        self.state.write(
            &format!("{}.sha256", self.key),
            digest(&index, log).as_bytes(),
        )
    }
}

pub fn prepare(
    workspace: &Utf8Path,
    path: &Utf8Path,
    log: &Utf8Path,
    reuse: Option<(&Utf8Path, &str)>,
) -> Result<bool, Failure> {
    ensure_parent(path)?;
    let saved = reuse
        .map(|(dir, context)| Saved::new(workspace, dir, context))
        .transpose()?;
    if let Some(saved) = &saved
        && saved.restore(path, log)?
    {
        return Ok(true);
    }
    let diagnostics = generate(workspace, path, log)?;
    if let Some(saved) = saved {
        saved.write(path, &diagnostics)?;
    }
    Ok(false)
}

fn ensure_parent(path: &Utf8Path) -> Result<(), Failure> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    Ok(())
}

fn generate(workspace: &Utf8Path, path: &Utf8Path, log: &Utf8Path) -> Result<Vec<u8>, Failure> {
    let output = Command::new("rust-analyzer")
        .arg("scip")
        .arg(workspace)
        .arg("--output")
        .arg(path)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()?;
    fs::write(log, &output.stderr)?;
    if !output.status.success() {
        return Err(format!("`rust-analyzer scip` failed; see {log}").into());
    }
    Ok(output.stderr)
}
