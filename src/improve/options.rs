use crate::experiment;
use camino::Utf8PathBuf;
use serde::Serialize;
#[derive(clap::Args)]
pub struct Args {
    #[command(flatten)]
    pub(super) trial: experiment::Options,
    /// Workspace-relative Rust file to share with the agent (repeatable)
    #[arg(long, required = true, value_name = "FILE")]
    pub(super) focus: Vec<String>,
    /// Quantity to reduce in the selected files
    #[arg(long,value_enum,default_value_t=Goal::Complexity)]
    pub(super) goal: Goal,
    /// Invoke the trusted agent and test its edits. Otherwise print the request.
    #[arg(long,requires_all=["agent","output"])]
    pub(super) execute: bool,
    /// Trusted program reading the request on stdin and returning one JSON object
    #[arg(long, requires = "execute", value_name = "PROGRAM")]
    pub(super) agent: Option<Utf8PathBuf>,
    /// Write a new patch here only when all gates pass
    #[arg(long, requires = "execute", value_name = "PATCH")]
    pub(super) output: Option<Utf8PathBuf>,
    /// Maximum proposals, each based on the original inputs
    #[arg(long,default_value_t=3,value_parser=clap::value_parser!(u32).range(1..=10))]
    pub(super) rounds: u32,
    /// Workspace-relative architecture policy
    #[arg(long)]
    pub(super) policy: Option<Utf8PathBuf>,
    /// Workspace-relative responsibility decisions
    #[arg(long)]
    pub(super) responsibilities: Option<Utf8PathBuf>,
    /// Workspace-relative verification declarations
    #[arg(long)]
    pub(super) checks: Option<Utf8PathBuf>,
    /// Workspace-relative scenario directory (repeatable)
    #[arg(long)]
    pub(super) scenarios: Vec<Utf8PathBuf>,
    /// Program that runs selected checks and scenarios
    #[arg(long, requires = "execute")]
    pub(super) runner: Option<Utf8PathBuf>,
}

#[derive(Clone, Copy, clap::ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Goal {
    /// Sum of branch decisions inside the selected functions
    Complexity,
    /// Sum of outgoing file dependency counts
    Coupling,
    /// Number of additional disconnected components
    Cohesion,
    /// Extra copies of identical substantial function bodies in the selection
    Duplication,
}
