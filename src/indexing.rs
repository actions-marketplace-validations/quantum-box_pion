//! Index reuse has the same opt-in context and input boundary as verification.
//! Keep the diagnostic log with the index, including on cache hits.
mod cache;
mod incremental;
use crate::cli::Failure;
use cache::Saved;
use camino::Utf8Path;
use std::fs;
use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

pub enum Outcome {
    Generated,
    Reused,
    Updated(usize),
}

pub fn prepare(
    workspace: &Utf8Path,
    path: &Utf8Path,
    log: &Utf8Path,
    reuse: Option<(&Utf8Path, &str)>,
    incremental: bool,
) -> Result<Outcome, Failure> {
    ensure_parent(path)?;
    let Some((dir, context)) = reuse else {
        generate(workspace, path, log)?;
        return Ok(Outcome::Generated);
    };
    let saved = Saved::new(workspace, dir, context, incremental)?;
    let snapshot = incremental
        .then(|| incremental::Snapshot::capture(&saved))
        .transpose()?;
    let outcome = prepare_cached(&saved, snapshot.as_ref(), workspace, path, log)?;
    if let Some(snapshot) = snapshot {
        snapshot.publish(&saved)?;
    }
    Ok(outcome)
}

fn prepare_cached(
    saved: &Saved,
    snapshot: Option<&incremental::Snapshot>,
    workspace: &Utf8Path,
    path: &Utf8Path,
    log: &Utf8Path,
) -> Result<Outcome, Failure> {
    if saved.restore(path, log)? {
        Ok(Outcome::Reused)
    } else if let Some((index, diagnostics, changed)) =
        snapshot.and_then(|s| s.update(saved, workspace))
    {
        fs::write(path, index)?;
        fs::write(log, &diagnostics)?;
        saved.write(path, &diagnostics)?;
        Ok(Outcome::Updated(changed))
    } else {
        let diagnostics = generate(workspace, path, log)?;
        saved.write(path, &diagnostics)?;
        Ok(Outcome::Generated)
    }
}

fn ensure_parent(path: &Utf8Path) -> Result<(), Failure> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    Ok(())
}

fn generate(workspace: &Utf8Path, path: &Utf8Path, log: &Utf8Path) -> Result<Vec<u8>, Failure> {
    let mut child = Command::new("rust-analyzer")
        .arg("scip")
        .arg(workspace)
        .arg("--output")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let stderr = child.stderr.take().ok_or("rust-analyzer has no stderr")?;
    let diagnostics = follow(stderr, io::stderr().is_terminal())?;
    let status = child.wait()?;
    fs::write(log, &diagnostics)?;
    if !status.success() {
        return Err(format!("`rust-analyzer scip` failed; see {log}").into());
    }
    Ok(diagnostics)
}

/// Read rust-analyzer's stderr to the end. On a terminal, redraw one status
/// line with its latest loading step and the elapsed time while it runs.
fn follow(stderr: impl Read + Send + 'static, show: bool) -> Result<Vec<u8>, Failure> {
    let (lines, received) = mpsc::channel();
    let reader = thread::spawn(move || forward(stderr, &lines));
    let started = Instant::now();
    let mut progress = Progress::default();
    while let Some(line) = poll(&received) {
        if let Some(line) = line {
            progress.read(&line);
        }
        if show {
            draw(&format!(
                "  rust-analyzer: {} ({} s)",
                progress.status(),
                started.elapsed().as_secs()
            ));
        }
    }
    if show {
        draw("");
    }
    let all = reader
        .join()
        .map_err(|_| "the rust-analyzer reader panicked")?;
    Ok(all?)
}

/// Keep every byte and pass each line on.
fn forward(stderr: impl Read, lines: &mpsc::Sender<String>) -> io::Result<Vec<u8>> {
    let mut all = Vec::new();
    let mut stderr = BufReader::new(stderr);
    let mut line = Vec::new();
    while stderr.read_until(b'\n', &mut line)? > 0 {
        all.extend_from_slice(&line);
        let _ = lines.send(String::from_utf8_lossy(&line).trim_end().to_owned());
        line.clear();
    }
    Ok(all)
}

/// The next line, `Some(None)` after a quiet interval, or `None` at the end.
fn poll(received: &mpsc::Receiver<String>) -> Option<Option<String>> {
    match received.recv_timeout(Duration::from_millis(250)) {
        Ok(line) => Some(Some(line)),
        Err(RecvTimeoutError::Timeout) => Some(None),
        Err(RecvTimeoutError::Disconnected) => None,
    }
}

fn draw(status: &str) {
    let mut stderr = io::stderr().lock();
    let _ = write!(stderr, "\r\x1b[2K{status}");
    let _ = stderr.flush();
}

/// The latest loading step rust-analyzer reported. It reports nothing while
/// it analyzes the crates, so diagnostics stand in for that step.
#[derive(Default)]
struct Progress {
    build_scripts: usize,
    proc_macros: usize,
    step: Step,
}

#[derive(Default, Debug, PartialEq)]
enum Step {
    #[default]
    Starting,
    Metadata,
    BuildScripts,
    ProcMacros,
    Analyzing,
    Done,
}

impl Progress {
    fn read(&mut self, line: &str) {
        if let Some(loading) = line.strip_prefix("rust-analyzer: Loading ") {
            if loading.starts_with("build script ") {
                self.build_scripts += 1;
                self.step = Step::BuildScripts;
            } else if loading.starts_with("proc-macro ") {
                self.proc_macros += 1;
                self.step = Step::ProcMacros;
            } else if self.step == Step::Starting {
                self.step = Step::Metadata;
            }
        } else if line.starts_with("Generating SCIP finished") {
            self.step = Step::Done;
        } else if !line.is_empty()
            && !line.starts_with("Generating SCIP start")
            && self.step != Step::Done
        {
            self.step = Step::Analyzing;
        }
    }

    fn status(&self) -> String {
        match self.step {
            Step::Starting => "starting".into(),
            Step::Metadata => "reading Cargo metadata".into(),
            Step::BuildScripts => format!("build scripts run: {}", self.build_scripts),
            Step::ProcMacros => format!("proc macros built: {}", self.proc_macros),
            Step::Analyzing => "analyzing and writing the index".into(),
            Step::Done => "done".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(lines: &[&str]) -> String {
        let mut progress = Progress::default();
        for line in lines {
            progress.read(line);
        }
        progress.status()
    }

    #[test]
    fn reports_the_latest_loading_step() {
        let start = "Generating SCIP start...";
        let metadata = "rust-analyzer: Loading cargo metadata: started";
        let script = "rust-analyzer: Loading build script serde run";
        let proc_macro = "rust-analyzer: Loading proc-macro serde_derive built";
        assert_eq!(after(&[start]), "starting");
        assert_eq!(after(&[start, metadata]), "reading Cargo metadata");
        assert_eq!(
            after(&[start, metadata, script, script]),
            "build scripts run: 2"
        );
        assert_eq!(after(&[start, script, proc_macro]), "proc macros built: 1");
        assert_eq!(
            after(&[start, proc_macro, "Bug: definition"]),
            "analyzing and writing the index"
        );
        assert_eq!(
            after(&[start, "Generating SCIP finished 14.2s", "  trailing"]),
            "done"
        );
    }

    #[test]
    fn keeps_the_whole_log_without_a_terminal() {
        let log = b"Generating SCIP start...\nrust-analyzer: Loading x\nlast";
        assert_eq!(follow(&log[..], false).unwrap(), log);
    }
}
