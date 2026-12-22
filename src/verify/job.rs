//! Cargo and external jobs, shared by the scheduler and execution reports.
use super::priority::Priority;
use camino::{Utf8Path, Utf8PathBuf};
use pion::PackageName;
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, Serialize)]
pub(super) struct Estimate {
    pub mean_us: u64,
    pub samples: u64,
    pub failures: u64,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    Test,
    Check,
    Clippy,
    Scenario,
    Verification,
    Audit,
}

#[derive(Debug, Serialize, Clone)]
pub(super) struct Job {
    pub(super) kind: Kind,
    pub(super) program: Option<Utf8PathBuf>,
    pub(super) arguments: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) expected: Vec<String>,
    /// Expected observations in known executables, including after a retry.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) witnesses: BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) priority: Option<Priority>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) timing: Option<Estimate>,
}

impl Job {
    pub(super) fn select(&mut self, names: Vec<String>) {
        self.arguments.extend(["--".into(), "--exact".into()]);
        self.arguments.extend(names.iter().cloned());
        self.expected = names;
    }

    pub(super) fn cargo(
        kind: Kind,
        manifest: &Utf8Path,
        packages: impl IntoIterator<Item = PackageName>,
        features: &[String],
    ) -> Self {
        let task = match kind {
            Kind::Check => "check",
            Kind::Clippy => "clippy",
            _ => "test",
        };
        let mut args = vec![
            task.to_owned(),
            "--manifest-path".to_owned(),
            manifest.to_string(),
            "--locked".into(),
            "--color".into(),
            "never".into(),
        ];
        if matches!(kind, Kind::Check | Kind::Clippy) {
            args.push("--all-targets".into());
        } else {
            args.push("--no-fail-fast".into());
        }
        for name in packages {
            args.extend(["--package".into(), name.to_string()]);
        }
        if !features.is_empty() {
            args.extend(["--features".into(), features.join(",")]);
        }
        if kind == Kind::Clippy {
            args.extend(["--".into(), "-D".into(), "warnings".into()]);
        }
        Self {
            kind,
            program: Some("cargo".into()),
            arguments: args,
            expected: vec![],
            witnesses: BTreeSet::new(),
            priority: None,
            timing: None,
        }
    }

    pub(super) fn display(&self) -> String {
        let mut fields = vec![self.program.as_deref().map_or("<runner>", |p| p.as_str())];
        fields.extend(self.arguments.iter().map(String::as_str));
        fields
            .into_iter()
            .map(|a| {
                if a.chars()
                    .all(|c| c.is_alphanumeric() || "-_/.:=,".contains(c))
                {
                    a.to_string()
                } else {
                    format!("{a:?}")
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}
