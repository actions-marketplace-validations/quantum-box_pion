//! Shared input and output for cargo-pion subcommands.

use camino::Utf8Path;
use pion::scip::Index;
use pion::symbols::SelectionLevel;
use pion::{ReferenceGraph, RepoPath, WorkspaceGraph, records};

pub(super) type Failure = Box<dyn std::error::Error>;

/// Prints a line to standard output. When the reader has gone away
/// (`cargo pion plan | head`), there is nobody left to tell, so stop quietly
/// instead of panicking as `println!` would.
macro_rules! say {
    ($($argument:tt)*) => {{
        use std::io::Write as _;
        if writeln!(std::io::stdout(), $($argument)*).is_err() {
            std::process::exit(0);
        }
    }};
}
pub(super) use say;

/// Builds the reference graph from whichever source was given.
pub(super) fn reference_graph(
    scip: Option<&Utf8Path>,
    refs: Option<&Utf8Path>,
    graph: &WorkspaceGraph,
    read: impl Fn(&RepoPath) -> Option<String>,
) -> Result<Option<ReferenceGraph>, Failure> {
    if let Some(path) = scip {
        let index = Index::decode(&std::fs::read(path)?)?;
        return Ok(Some(ReferenceGraph::build_with_source(
            &index,
            graph,
            SelectionLevel::All,
            read,
        )));
    }
    if let Some(directory) = refs {
        let records = records::read_directory(directory)?;
        return Ok(Some(ReferenceGraph::from_records(&records, graph)));
    }
    Ok(None)
}
