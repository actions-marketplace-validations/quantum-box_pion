//! Repository-relative paths are independent of file classification and package ownership.

use std::fmt;

use camino::{Utf8Path, Utf8PathBuf};
use serde::{Deserialize, Serialize};

/// A path relative to the repository root, with `/` separators.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RepoPath(Utf8PathBuf);

/// Why a string is not a repository-relative path.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RepoPathError {
    #[error("path is empty")]
    Empty,
    #[error("path `{0}` is absolute")]
    Absolute(String),
    #[error("path `{0}` leaves the repository")]
    Escapes(String),
}

impl RepoPath {
    /// Accepts the paths `git diff --name-only` prints: relative, normalized,
    /// never pointing outside the repository.
    pub fn parse(raw: &str) -> Result<Self, RepoPathError> {
        if raw.is_empty() {
            return Err(RepoPathError::Empty);
        }
        let path = Utf8Path::new(raw);
        if path.is_absolute() {
            return Err(RepoPathError::Absolute(raw.to_owned()));
        }
        if path.components().any(|part| part.as_str() == "..") {
            return Err(RepoPathError::Escapes(raw.to_owned()));
        }
        Ok(Self(path.to_owned()))
    }

    pub fn as_path(&self) -> &Utf8Path {
        &self.0
    }

    pub fn file_name(&self) -> Option<&str> {
        self.0.file_name()
    }
}

impl fmt::Display for RepoPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.as_str().fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_path_rejects_paths_outside_the_repository() {
        assert_eq!(RepoPath::parse(""), Err(RepoPathError::Empty));
        assert_eq!(
            RepoPath::parse("/etc/passwd"),
            Err(RepoPathError::Absolute("/etc/passwd".into()))
        );
        assert_eq!(
            RepoPath::parse("a/../../b"),
            Err(RepoPathError::Escapes("a/../../b".into()))
        );
        assert!(RepoPath::parse("packages/auth/src/lib.rs").is_ok());
    }
}
