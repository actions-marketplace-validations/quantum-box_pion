//! Opt-in reuse for trusted, repeatable jobs. Hash the complete Git-visible
//! checkout, not just the files selected by the planner. Ignored inputs and
//! services must be identified by the caller's explicit context.
use super::job::{Job, Kind};
use super::plan::{Options, Schedule};
use crate::cli::Failure;
use crate::reuse::{State, version};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;

#[derive(Serialize, Deserialize)]
struct Pass {
    key: String,
    tests: Vec<String>,
}

pub(super) struct Cache {
    state: State,
    generation: String,
    pending: BTreeMap<String, Pass>,
}

impl Cache {
    pub fn open(schedule: &Schedule, options: &Options) -> Result<Option<Self>, Failure> {
        let Some(dir) = &options.reuse_dir else {
            return Ok(None);
        };
        let context = options.context.as_deref().ok_or("missing cache context")?;
        let state = State::new(&schedule.root, dir, context)?;
        let generation = match fs::read_to_string(state.dir.join("audit")) {
            Ok(value) => value,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        Ok(Some(Self {
            state,
            generation,
            pending: BTreeMap::new(),
        }))
    }

    pub fn key(&self, job: &Job) -> Result<Option<String>, Failure> {
        // External runners may depend on state outside Git, and the audit
        // needs fresh observations. Neither may replay a pass.
        if !matches!(job.kind, Kind::Test | Kind::Clippy | Kind::Check) {
            return Ok(None);
        }
        let mut hash = Sha256::new();
        // Ordering evidence does not change the command or its obligations.
        let identity;
        let command = if job.priority.is_some() || job.timing.is_some() {
            identity = Job {
                priority: None,
                timing: None,
                ..job.clone()
            };
            &identity
        } else {
            job
        };
        serde_json::to_writer(&mut hash, &(&self.state.dir, &self.generation, command))?;
        if job.kind == Kind::Clippy {
            version(&mut hash, "cargo", &["clippy", "--version"])?;
        }
        Ok(Some(format!("{:x}", hash.finalize())))
    }

    pub fn read(&self, key: &str) -> Option<Vec<String>> {
        if self.needs_audit() {
            return None;
        }
        let path = self.state.dir.join(format!("{key}.json"));
        let p: Pass = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        (p.key == key).then_some(p.tests)
    }

    pub fn remember(&mut self, key: String, tests: &[String]) {
        self.pending.insert(
            key.clone(),
            Pass {
                key,
                tests: tests.to_vec(),
            },
        );
    }

    pub fn needs_audit(&self) -> bool {
        self.generation == "retry"
    }

    /// Invalidate previously trusted receipts if a full run finds a problem.
    /// A partial rerun cannot clear a failed audit for the same checkout.
    pub fn finish(self, passed: bool, audit: Option<bool>) -> Result<(), Failure> {
        self.state.check()?;
        if audit == Some(false) {
            return self.state.write("audit", b"retry");
        }
        if self.needs_audit() && audit == Some(true) {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
            return self
                .state
                .write("audit", now.as_nanos().to_string().as_bytes());
        }
        if !passed {
            return Ok(());
        }
        self.publish()
    }

    fn publish(self) -> Result<(), Failure> {
        for (key, pass) in self.pending {
            self.state
                .write(&format!("{key}.json"), &serde_json::to_vec(&pass)?)?;
        }
        Ok(())
    }
}
