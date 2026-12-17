//! Run an explicitly requested tool without a shell, capture its output,
//! and bound the lifetime of the process group, including test binaries.
use crate::cli::Failure;
use crate::experiment::wait_for_trial;
use camino::Utf8Path;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub struct Output {
    pub code: Option<i32>,
    pub passed: bool,
    pub timed_out: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub(super) struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Scratch {
    pub(super) fn path(&self) -> Result<&Utf8Path, Failure> {
        Utf8Path::from_path(&self.0).ok_or_else(|| "non-UTF-8 temp directory".into())
    }

    pub(super) fn new() -> Result<Self, Failure> {
        let name = format!(
            "pion-job-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        );
        let directory = std::env::temp_dir().join(name);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&directory)?;
        Ok(Self(directory))
    }
    fn bind(
        &self,
        command: &mut Command,
        input: Option<&[u8]>,
        merge: bool,
    ) -> Result<(), Failure> {
        let out = self.0.join("output");
        let err = self.0.join("error");
        let stdin = if let Some(body) = input {
            let data = self.0.join("request");
            fs::write(&data, body)?;
            Stdio::from(fs::File::open(data)?)
        } else {
            Stdio::null()
        };
        let stdout = fs::File::create(&out)?;
        let stderr = if merge {
            stdout.try_clone()?
        } else {
            fs::File::create(&err)?
        };
        command.stdin(stdin).stdout(stdout).stderr(stderr);

        Ok(())
    }
}
pub fn capture(
    command: &mut Command,
    input: Option<&[u8]>,
    timeout: u64,
    merge: bool,
) -> Result<Output, Failure> {
    let tmp = Scratch::new()?;
    tmp.bind(command, input, merge)?;
    finish(command, &tmp, timeout, merge)
}

/// Like [`capture`], but the tool writes its stderr, such as a progress line,
/// to ours. The returned `stderr` is empty.
pub fn capture_stdout(command: &mut Command, timeout: u64) -> Result<Output, Failure> {
    let tmp = Scratch::new()?;
    tmp.bind(command, None, false)?;
    command.stderr(Stdio::inherit());
    finish(command, &tmp, timeout, false)
}

fn finish(
    command: &mut Command,
    tmp: &Scratch,
    timeout: u64,
    merge: bool,
) -> Result<Output, Failure> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let start = Instant::now();
    let status = wait_for_trial(command.spawn()?, start, Duration::from_secs(timeout))?;
    Ok(Output {
        code: status.and_then(|s| s.code()),
        passed: status.is_some_and(|s| s.success()),
        timed_out: status.is_none(),
        stdout: fs::read(tmp.0.join("output"))?,
        stderr: if merge {
            vec![]
        } else {
            fs::read(tmp.0.join("error"))?
        },
    })
}
