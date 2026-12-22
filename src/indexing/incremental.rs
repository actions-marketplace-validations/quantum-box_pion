//! Use Git for the previous source text, retaining only digests in the cache.
//! Every unknown change falls through to a fresh rust-analyzer invocation.
use super::cache::Saved;
use crate::cli::Failure;
use crate::{experiment, reuse, selection::roles};
use camino::Utf8Path;
use pion::{ChangeSet, RepoPath, WorkspaceGraph, git, scip};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::process::Command;

#[derive(Serialize, Deserialize)]
pub(super) struct Snapshot {
    head: String,
    entry: String,
    files: BTreeMap<RepoPath, (u32, String)>,
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

impl Snapshot {
    pub(super) fn capture(saved: &Saved) -> Result<Self, Failure> {
        let head = Command::new("git")
            .current_dir(&saved.root)
            .args(["rev-parse", "--verify", "HEAD"])
            .output()?;
        if !head.status.success() {
            return Err("cannot resolve index revision".into());
        }
        let head = String::from_utf8(head.stdout)?.trim().to_owned();
        let mut files = BTreeMap::new();
        for path in experiment::paths(&saved.root, true)? {
            let file = saved.root.join(path.as_path());
            #[cfg(unix)]
            let mode = {
                use std::os::unix::fs::PermissionsExt;
                file.metadata()?.permissions().mode()
            };
            #[cfg(not(unix))]
            let mode = 0;
            let mut h = Sha256::new();
            std::io::copy(&mut fs::File::open(&file)?, &mut h)?;
            files.insert(path, (mode, format!("{:x}", h.finalize())));
        }
        Ok(Self {
            head,
            entry: saved.state.dir.file_name().unwrap().into(),
            files,
        })
    }

    fn name(saved: &Saved) -> String {
        format!("{}.snapshot", saved.key)
    }

    pub(super) fn publish(&self, saved: &Saved) -> Result<(), Failure> {
        // Keep the last Git-backed baseline during successive working edits.
        // Never copy uncommitted source into this cache.
        let revision = git::Revision::parse(&self.head)?;
        if git::changed_paths(&saved.root, &revision, None)?
            .iter()
            .any(|p| p.as_path().extension() == Some("rs"))
        {
            return Ok(());
        }
        let payload = serde_json::to_vec(self)?;
        let mut bytes = hash(&payload).into_bytes();
        bytes.extend(payload);
        reuse::atomic_write(
            saved.state.dir.parent().unwrap(),
            &Self::name(saved),
            &bytes,
        )
    }

    fn previous(saved: &Saved) -> Option<Self> {
        let dir = saved.state.dir.parent()?;
        let bytes = fs::read(dir.join(Self::name(saved))).ok()?;
        let (checksum, payload) = bytes.split_at_checked(64)?;
        if hash(payload).as_bytes() != checksum {
            return None;
        }
        let old: Self = serde_json::from_slice(payload).ok()?;
        if old.entry.len() != 64 || !old.entry.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        Some(old)
    }

    fn changed(&self, old: &Self) -> Vec<RepoPath> {
        let mut paths: Vec<_> = self
            .files
            .keys()
            .chain(old.files.keys())
            .filter(|p| self.files.get(p) != old.files.get(p))
            .cloned()
            .collect();
        paths.sort();
        paths.dedup();
        paths
    }

    pub(super) fn update(
        &self,
        saved: &Saved,
        workspace: &Utf8Path,
    ) -> Option<(Vec<u8>, Vec<u8>, usize)> {
        let old = Self::previous(saved)?;
        let maps = self.maps(&old, saved, workspace)?;
        let dir = saved.state.dir.parent()?.join(&old.entry);
        let (index, mut log) = saved.read_at(&dir)?;
        let bytes = scip::relocate_lines(&index, &maps)?;
        scip::Index::decode(&bytes).ok()?;
        let note = b"\nPion: diagnostics below belong to the previous full index.\n";
        if !log.starts_with(note) {
            log.splice(..0, note.iter().copied());
        }
        Some((bytes, log, maps.len()))
    }

    fn maps(
        &self,
        old: &Self,
        saved: &Saved,
        workspace: &Utf8Path,
    ) -> Option<BTreeMap<String, BTreeMap<u32, u32>>> {
        let changed = self.changed(old);
        if changed.is_empty() {
            return None;
        }
        let (docs, rust): (Vec<_>, Vec<_>) = changed
            .into_iter()
            .partition(|p| p.as_path().extension() == Some("md"));
        check_documents(workspace, &saved.root, docs)?;
        let prefix = workspace.strip_prefix(&saved.root).ok()?;
        let mut maps = BTreeMap::new();
        for path in rust {
            let key = path
                .as_path()
                .strip_prefix(prefix)
                .ok()?
                .as_str()
                .to_owned();
            let original = old.source(&saved.root, &path, self)?;
            let current = fs::read_to_string(saved.root.join(path.as_path())).ok()?;
            maps.insert(key, crate::relocation::map(&original, &current)?);
        }
        Some(maps)
    }

    fn source(&self, root: &Utf8Path, path: &RepoPath, current: &Self) -> Option<String> {
        let (previous, digest) = self.files.get(path)?;
        if *previous != current.files.get(path)?.0
            || path.as_path().extension() != Some("rs")
            || path.file_name() == Some("build.rs")
        {
            return None;
        }
        let revision = git::Revision::parse(&self.head).ok()?;
        let text = git::file_at(root, &revision, path).ok()??;
        (hash(text.as_bytes()) == *digest).then_some(text)
    }
}

fn check_documents(workspace: &Utf8Path, root: &Utf8Path, docs: Vec<RepoPath>) -> Option<()> {
    if docs.is_empty() {
        return Some(());
    }
    let graph = WorkspaceGraph::load(&workspace.join("Cargo.toml"), root).ok()?;
    let changes = ChangeSet::classify(docs, &graph);
    let roles = roles::detect(&graph, root, &changes, None).ok()?;
    (roles.documentation.len() == changes.files().len()).then_some(())
}
