use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

pub struct Fixture(pub PathBuf);
impl Fixture {
    pub fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        loop {
            let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
                "pion-sample-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&dir) {
                Ok(()) => {
                    let repo = Self(dir.canonicalize().unwrap());
                    repo.write(
                        "Cargo.toml",
                        "[package]\nname='sample'\nversion='0.1.0'\nedition='2024'\n[workspace]\n",
                    );
                    repo.write("src/lib.rs", "pub fn value()->u32{1}\n");
                    repo.write(".gitignore", "/target/\n");
                    repo.run("git", &["init", "-q"]);
                    repo.run("cargo", &["generate-lockfile", "--offline"]);
                    repo.commit();
                    return repo;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        }
    }

    pub fn write(&self, file: &str, text: &str) {
        let path = self.0.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn cmd(&self, name: &str) -> Command {
        let mut cmd = Command::new(name);
        cmd.current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("CARGO_TARGET_DIR")
            .env("CARGO_NET_OFFLINE", "true");
        cmd
    }

    pub fn commit(&self) {
        self.run("git", &["add", "."]);
        self.run(
            "git",
            &[
                "-c",
                "user.name=Pion",
                "-c",
                "user.email=pion@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "Sample",
            ],
        );
    }

    pub fn run(&self, name: &str, args: &[&str]) {
        let out = self.cmd(name).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    pub fn pion(&self, args: &[&str], code: i32) -> Output {
        let out = self
            .cmd(env!("CARGO_BIN_EXE_cargo-pion"))
            .arg("pion")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(code),
            "{args:?}: {}\n{}",
            String::from_utf8_lossy(&out.stderr),
            String::from_utf8_lossy(&out.stdout[..out.stdout.len().min(700)])
        );
        out
    }
    pub fn json(&self, args: &[&str], code: i32) -> serde_json::Value {
        let out = self.pion(args, code);
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
