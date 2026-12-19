//! Replaces the installed `cargo-pion` with a newer build from GitHub.
//!
//! The build runs through `cargo install`, so it needs a Rust toolchain.
//! When the running binary sits in a `bin` directory, the new one goes into
//! that same directory, so the copy on `PATH` is the one that changes.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crate::cli::{Failure, say};

const REPOSITORY: &str = "https://github.com/quantum-box/pion";

#[derive(clap::Args)]
pub(super) struct Args {
    /// Install this release tag, such as v0.2.0, instead of the latest commit on main
    #[arg(long, value_name = "TAG")]
    tag: Option<String>,
    /// Rebuild even when the installed build is already the requested one
    #[arg(long)]
    force: bool,
}

pub(super) fn run(args: &Args) -> Result<ExitCode, Failure> {
    let root = std::env::current_exe()
        .ok()
        .and_then(|exe| install_root(&exe));
    let mut command = install_command(args, root.as_deref());
    say!("running {}", describe(&command));
    // A workspace's rust-toolchain file must not pick the compiler.
    let status = command.current_dir(std::env::temp_dir()).status()?;
    Ok(if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The directory `cargo install --root` takes for `exe`: the parent of its
/// `bin` directory, or nothing when it is installed some other way.
fn install_root(exe: &Path) -> Option<PathBuf> {
    let bin = exe.parent()?;
    (bin.file_name()? == "bin").then(|| bin.parent().map(Path::to_path_buf))?
}

fn install_command(args: &Args, root: Option<&Path>) -> Command {
    let mut command = Command::new("cargo");
    command.args(["install", "--locked", "--git", REPOSITORY]);
    if let Some(tag) = &args.tag {
        command.args(["--tag", tag]);
    }
    if args.force {
        command.arg("--force");
    }
    if let Some(root) = root {
        command.arg("--root").arg(root);
    }
    command.arg("cargo-pion");
    command
}

fn describe(command: &Command) -> String {
    std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|part| part.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_next_to_the_running_binary() {
        let root = install_root(Path::new("/home/me/.cargo/bin/cargo-pion"));
        assert_eq!(root.as_deref(), Some(Path::new("/home/me/.cargo")));
        assert_eq!(install_root(Path::new("/opt/pion/cargo-pion")), None);
    }

    #[test]
    fn builds_the_requested_release() {
        let args = Args {
            tag: Some("v0.2.0".into()),
            force: true,
        };
        let command = install_command(&args, Some(Path::new("/home/me/.cargo")));
        assert_eq!(
            describe(&command),
            "cargo install --locked --git https://github.com/quantum-box/pion \
             --tag v0.2.0 --force --root /home/me/.cargo cargo-pion"
        );
        let latest = install_command(
            &Args {
                tag: None,
                force: false,
            },
            None,
        );
        assert_eq!(
            describe(&latest),
            "cargo install --locked --git https://github.com/quantum-box/pion cargo-pion"
        );
    }
}
