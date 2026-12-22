//! Inputs for opted-in local reuse. The caller supplies an explicit identity
//! for any ignored inputs, services, Cargo configuration and environment.
use crate::cli::Failure;
use crate::experiment;
use camino::{Utf8Path, Utf8PathBuf};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::process::Command;

pub struct State {
    pub dir: Utf8PathBuf,
    pub namespace: String,
    root: Utf8PathBuf,
    initial: String,
}

fn file(hash: &mut Sha256, path: &Utf8Path) -> Result<(), Failure> {
    let mut f = fs::File::open(path)?;
    let metadata = f.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        hash.update(metadata.permissions().mode().to_le_bytes());
    }
    hash.update(metadata.len().to_le_bytes());
    if std::io::copy(&mut f, hash)? != metadata.len() {
        return Err(format!("input changed while hashing {path}").into());
    }
    Ok(())
}

fn inputs(root: &Utf8Path) -> Result<String, Failure> {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, &root)?;
    let head = Command::new("git")
        .current_dir(root)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()?;
    if !head.status.success() {
        return Err("cache needs a committed HEAD".into());
    }
    hash.update(head.stdout);
    for path in experiment::paths(root, true)? {
        serde_json::to_writer(&mut hash, &path)?;
        file(&mut hash, &root.join(path.as_path()))?;
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn identity(context: &str) -> Result<Sha256, Failure> {
    if context.trim().is_empty() {
        return Err("empty verification context".into());
    }
    let mut hash = Sha256::new();
    serde_json::to_writer(
        &mut hash,
        &("pion-reuse-v2", env!("CARGO_PKG_VERSION"), context),
    )?;
    let cwd = std::env::current_dir()?;
    serde_json::to_writer(&mut hash, &cwd)?;
    for name in [
        "RUSTC",
        "RUSTUP_TOOLCHAIN",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "RUSTFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_BUILD_TARGET",
        "RUSTDOCFLAGS",
        "RUST_TEST_THREADS",
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_TARGET_DIR",
        "CARGO_BUILD_BUILD_DIR",
        "CARGO_HOME",
        "RUSTUP_HOME",
    ] {
        serde_json::to_writer(
            &mut hash,
            &(
                name,
                std::env::var_os(name)
                    .as_deref()
                    .map(|s| s.as_encoded_bytes()),
            ),
        )?;
    }
    version(&mut hash, "cargo", &["-Vv"])?;
    version(&mut hash, "rustc", &["-vV"])?;
    Ok(hash)
}

pub fn version(hash: &mut Sha256, program: &str, args: &[&str]) -> Result<(), Failure> {
    let info = Command::new(program).args(args).output()?;
    if !info.status.success() {
        return Err(format!("unable to identify {program} for reuse").into());
    }
    hash.update(info.stdout);
    Ok(())
}

fn trusted_directory(root: &Utf8Path, dir: &Utf8Path) -> Result<Utf8PathBuf, Failure> {
    fs::create_dir_all(dir)?;
    let dir = dir.canonicalize_utf8()?;
    if let Ok(path) = dir.strip_prefix(root) {
        let status = Command::new("git")
            .current_dir(root)
            .args(["check-ignore", "-q", "--"])
            .arg(path)
            .status()?;
        if path.as_str().is_empty() || !status.success() {
            return Err(
                "choose a trusted reuse directory outside the repository or ignored by Git".into(),
            );
        }
    }

    Ok(dir)
}

impl State {
    pub fn new(root: &Utf8Path, dir: &Utf8Path, context: &str) -> Result<Self, Failure> {
        let dir = trusted_directory(root, dir)?;
        let initial = inputs(root)?;
        let mut hash = identity(context)?;
        serde_json::to_writer(&mut hash, &root)?;
        let namespace = format!("{:x}", hash.clone().finalize());
        hash.update(initial.as_bytes());
        Ok(Self {
            dir: dir.join(format!("{:x}", hash.finalize())),
            namespace,
            root: root.to_owned(),
            initial,
        })
    }

    pub fn check(&self) -> Result<(), Failure> {
        if inputs(&self.root)? != self.initial {
            return Err(
                "verification inputs changed while running; results cannot be reused".into(),
            );
        }
        Ok(())
    }

    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<(), Failure> {
        atomic_write(&self.dir, name, bytes)
    }
}

pub(crate) fn atomic_write(dir: &Utf8Path, name: &str, bytes: &[u8]) -> Result<(), Failure> {
    fs::create_dir_all(dir)?;
    let target = dir.join(name);
    let tmp = dir.join(format!("{name}.{}.tmp", std::process::id()));
    let mut f = fs::File::create_new(&tmp)?;
    f.write_all(bytes)?;
    drop(f);
    fs::rename(tmp, target)?;
    Ok(())
}
