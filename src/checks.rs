//! Selection of verification jobs from their declared repository inputs.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use camino::{Utf8Component, Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};

use crate::change::{ChangeSet, FileKind, RepoPath, RepoPathError};

#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error(transparent)]
    Toml(#[from] toml::de::Error),
    #[error("a verification check needs a nonempty ID")]
    EmptyId,
    #[error("check `{0}` must use a nonempty invariant when supplied")]
    EmptyInvariant(String),
    #[error("check `{0}` can only name a nonempty symbol on an implementation input")]
    InvalidSymbol(String),
    #[error("check `{0}` needs a one-to-one rename between distinct build inputs")]
    InvalidRename(String),
    #[error("verification check `{0}` is declared more than once")]
    DuplicateId(String),
    #[error("invalid input for verification check `{id}`: {source}")]
    InvalidInput { id: String, source: RepoPathError },
}

#[derive(Debug)]
pub struct Manifest {
    checks: BTreeMap<String, Declaration>,
}

#[derive(Debug, Serialize)]
pub struct Declaration {
    pub invariant: Option<String>,
    pub inputs: Vec<Input>,
    /// Historical names are review evidence only. Selection uses current paths.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub build_moves: BTreeMap<RepoPath, RepoPath>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    checks: Vec<DeclaredCheck>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclaredCheck {
    id: String,
    invariant: Option<String>,
    #[serde(default)]
    inputs: Vec<DeclaredInput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclaredInput {
    kind: InputKind,
    symbol: Option<String>,
    path: String,
    renamed_from: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Input {
    pub kind: InputKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    pub path: RepoPath,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
    Implementation,
    Specification,
    Model,
    Build,
}

impl fmt::Display for InputKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Implementation => "implementation",
            Self::Specification => "specification",
            Self::Model => "model",
            Self::Build => "build",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invariant: Option<String>,
    pub selected: bool,
    pub inputs: Vec<Input>,
    pub reasons: Vec<Reason>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum Reason {
    InputChanged {
        kind: InputKind,
        input: RepoPath,
        path: RepoPath,
    },
    InputUnavailable {
        input: RepoPath,
    },
    NoInputsDeclared,
    ManifestChanged {
        path: RepoPath,
    },
    WorkspaceInputChanged {
        path: RepoPath,
    },
    UnclassifiedChange {
        path: RepoPath,
    },
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputChanged { kind, input, path } if input == path => {
                write!(f, "{kind} input changed at {path}")
            }
            Self::InputChanged { kind, input, path } => {
                write!(f, "{path} changed under {kind} input {input}")
            }
            Self::InputUnavailable { input } => write!(
                f,
                "declared input is unavailable at the planned revision: {input}"
            ),
            Self::NoInputsDeclared => f.write_str("the check has no declared inputs"),
            Self::ManifestChanged { path } => write!(f, "verification manifest changed at {path}"),
            Self::WorkspaceInputChanged { path } => {
                write!(f, "workspace build input changed at {path}")
            }
            Self::UnclassifiedChange { path } => {
                write!(f, "no rule accounts for the changed path {path}")
            }
        }
    }
}

fn input_path(id: &str, raw: &str) -> Result<RepoPath, ManifestError> {
    let invalid = |source| ManifestError::InvalidInput {
        id: id.into(),
        source,
    };
    let valid = RepoPath::parse(raw).map_err(invalid)?;
    let normalized: Utf8PathBuf = valid
        .as_path()
        .components()
        .filter_map(|component| match component {
            Utf8Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    RepoPath::parse(if normalized.as_str().is_empty() {
        "."
    } else {
        normalized.as_str()
    })
    .map_err(invalid)
}

#[derive(Default)]
struct BuildMoves {
    paths: BTreeMap<RepoPath, RepoPath>,
    endpoints: BTreeSet<RepoPath>,
}

impl BuildMoves {
    fn insert(&mut self, old: RepoPath, new: RepoPath) -> bool {
        if !self.endpoints.insert(old.clone()) || !self.endpoints.insert(new.clone()) {
            return false;
        }
        self.paths.insert(old, new);
        true
    }
}

impl DeclaredInput {
    fn normalize(self, id: &str, moves: &mut BuildMoves) -> Result<Input, ManifestError> {
        if self
            .symbol
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || self.kind != InputKind::Implementation)
        {
            return Err(ManifestError::InvalidSymbol(id.into()));
        }
        let path = input_path(id, &self.path)?;
        if let Some(old) = self.renamed_from {
            let old = input_path(id, &old)?;
            if self.kind != InputKind::Build || !moves.insert(old, path.clone()) {
                return Err(ManifestError::InvalidRename(id.into()));
            }
        }
        Ok(Input {
            kind: self.kind,
            symbol: self.symbol,
            path,
        })
    }
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let document: ManifestFile = toml::from_str(text)?;
        let mut checks = BTreeMap::new();
        for check in document.checks {
            let id = check.id.trim().to_owned();
            if id.is_empty() {
                return Err(ManifestError::EmptyId);
            }
            if check
                .invariant
                .as_ref()
                .is_some_and(|s| s.trim().is_empty())
            {
                return Err(ManifestError::EmptyInvariant(id));
            }
            let mut moves = BuildMoves::default();
            let inputs = check
                .inputs
                .into_iter()
                .map(|input| input.normalize(&id, &mut moves))
                .collect::<Result<BTreeSet<_>, _>>()?;
            if checks
                .insert(
                    id.clone(),
                    Declaration {
                        invariant: check.invariant,
                        inputs: inputs.into_iter().collect(),
                        build_moves: moves.paths,
                    },
                )
                .is_some()
            {
                return Err(ManifestError::DuplicateId(id));
            }
        }
        Ok(Self { checks })
    }

    pub fn declarations(self) -> BTreeMap<String, Declaration> {
        self.checks
    }

    pub fn paths(&self) -> BTreeSet<&RepoPath> {
        self.checks
            .values()
            .flat_map(|d| &d.inputs)
            .map(|input| &input.path)
            .collect()
    }

    pub fn select(
        self,
        changes: &ChangeSet,
        manifest_path: Option<&RepoPath>,
        available: &BTreeSet<RepoPath>,
        uncovered: &mut Vec<RepoPath>,
    ) -> BTreeMap<String, Decision> {
        if self.checks.is_empty() {
            return BTreeMap::new();
        }
        let paths = self.paths();
        uncovered.retain(|path| {
            manifest_path != Some(path) && !paths.iter().any(|input| covers(input, path))
        });
        let common_reasons: BTreeSet<_> = changes
            .files()
            .iter()
            .filter_map(|file| {
                if manifest_path == Some(&file.path) {
                    Some(Reason::ManifestChanged {
                        path: file.path.clone(),
                    })
                } else if matches!(file.kind, FileKind::WorkspaceGlobal) {
                    Some(Reason::WorkspaceInputChanged {
                        path: file.path.clone(),
                    })
                } else {
                    None
                }
            })
            .chain(
                uncovered
                    .iter()
                    .cloned()
                    .map(|path| Reason::UnclassifiedChange { path }),
            )
            .collect();
        self.checks
            .into_iter()
            .map(|(id, declaration)| {
                let Declaration {
                    invariant, inputs, ..
                } = declaration;
                let mut reasons = common_reasons.clone();
                if inputs.is_empty() {
                    reasons.insert(Reason::NoInputsDeclared);
                }
                for input in &inputs {
                    if !available.contains(&input.path) {
                        reasons.insert(Reason::InputUnavailable {
                            input: input.path.clone(),
                        });
                    }
                    for file in changes.files() {
                        if covers(&input.path, &file.path) {
                            reasons.insert(Reason::InputChanged {
                                kind: input.kind,
                                input: input.path.clone(),
                                path: file.path.clone(),
                            });
                        }
                    }
                }
                (
                    id,
                    Decision {
                        invariant,
                        selected: !reasons.is_empty(),
                        inputs,
                        reasons: reasons.into_iter().collect(),
                    },
                )
            })
            .collect()
    }
}

pub fn covers(input: &RepoPath, path: &RepoPath) -> bool {
    input.as_path() == "." || path.as_path().starts_with(input.as_path())
}

/// An input in the checkout is available if its path can be resolved
/// without following a symlink to an undeclared path.
pub fn available_in_checkout(repository: &Utf8Path, path: &RepoPath) -> bool {
    let input = repository.join(path.as_path());
    input
        .canonicalize_utf8()
        .is_ok_and(|resolved| resolved == input)
        && input
            .metadata()
            .is_ok_and(|metadata| metadata.is_file() || metadata.is_dir())
}
