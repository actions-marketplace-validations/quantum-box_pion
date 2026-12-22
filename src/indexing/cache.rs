//! Exact index and log receipts, namespaced by workspace, tools and context.
use crate::cli::Failure;
use crate::reuse::{State, version};
use camino::Utf8Path;
use pion::git;
use sha2::{Digest, Sha256};
use std::fs;

pub(super) struct Saved {
    pub(super) state: State,
    pub(super) key: String,
    pub(super) root: camino::Utf8PathBuf,
}

fn digest(index: &[u8], log: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update((index.len() as u64).to_le_bytes());
    hash.update(index);
    hash.update(log);
    format!("{:x}", hash.finalize())
}

impl Saved {
    pub(super) fn new(
        workspace: &Utf8Path,
        dir: &Utf8Path,
        context: &str,
        incremental: bool,
    ) -> Result<Self, Failure> {
        let root = git::repository_root(workspace)?.canonicalize_utf8()?;
        let state = State::new(&root, dir, context)?;
        let mut hash = Sha256::new();
        serde_json::to_writer(
            &mut hash,
            &("scip-v3", workspace, &state.namespace, incremental),
        )?;
        version(&mut hash, "rust-analyzer", &["--version"])?;
        let key = format!("{:x}", hash.finalize());
        Ok(Self { state, key, root })
    }

    fn read(&self) -> Option<(Vec<u8>, Vec<u8>)> {
        self.read_at(&self.state.dir)
    }

    pub(super) fn read_at(&self, dir: &Utf8Path) -> Option<(Vec<u8>, Vec<u8>)> {
        let path = |ext: &str| dir.join(format!("{}.{ext}", self.key));
        let checksum = fs::read_to_string(path("sha256")).ok()?;
        let index = fs::read(path("scip")).ok()?;
        let log = fs::read(path("log")).ok()?;
        (digest(&index, &log) == checksum).then_some((index, log))
    }

    pub(super) fn restore(&self, path: &Utf8Path, log: &Utf8Path) -> Result<bool, Failure> {
        let Some((index, diagnostics)) = self.read() else {
            return Ok(false);
        };
        fs::write(path, index)?;
        fs::write(log, diagnostics)?;
        self.state.check()?;
        Ok(true)
    }

    pub(super) fn write(&self, index: &Utf8Path, log: &[u8]) -> Result<(), Failure> {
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
