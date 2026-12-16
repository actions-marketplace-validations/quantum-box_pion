//! Evidence about design. None of this module participates in selecting tests.
mod data;
mod domains;
pub use domains::Link as DomainLink;
mod profile;
pub use profile::Profile;
mod metrics;
pub mod roles;
pub use metrics::Module;

use camino::Utf8PathBuf;
use pion::symbols::insights::{Insights, Lookup};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

use crate::catalog::Catalog;
use crate::cli::Failure;
use crate::observed::Comparison;
use crate::priorities::Metrics;
use crate::source::{Input, Routine};

#[derive(clap::Args, Default, PartialEq, Eq)]
pub struct DesignOptions {
    /// Human-reviewed responsibility groups and rejected proposals (TOML)
    #[arg(long, value_name = "FILE")]
    pub responsibilities: Option<Utf8PathBuf>,
    /// Optional machine proposals bound to this graph (JSON)
    #[arg(long, value_name = "FILE")]
    pub suggestions: Option<Utf8PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Totals {
    pub functions: usize,
    pub disconnected: usize,
    pub shared_bodies: usize,
    pub public_functions: usize,
    pub mixed_roles: usize,
    pub implicit_pairs: usize,
    pub untested: usize,
    pub violations: usize,
    pub survivors: usize,
    pub unmatched: usize,
}

#[derive(Debug, Serialize)]
pub struct Design {
    pub revision: String,
    pub profiles: BTreeMap<usize, Profile>,
    pub modules: Vec<Module>,
    pub packages: Vec<metrics::Package>,
    pub resources: Vec<data::Resource>,
    pub unresolved: Vec<data::Unresolved>,
    pub large_resources: usize,
    pub connections: Vec<metrics::Connection>,
    pub groups: Vec<roles::Group>,
    pub domain_links: Vec<DomainLink>,
    pub totals: Totals,
    pub policies: BTreeMap<String, usize>,
    pub invariants: BTreeMap<String, String>,
    pub guarantees: Guarantees,
}

/// Keep the meaning of each guard alongside the observed counts. A stable
/// ID and unchanged violation count can otherwise conceal a removed input.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Guarantees {
    pub boundaries: BTreeMap<String, crate::policy::Rule>,
    pub active: BTreeSet<String>,
    pub inputs: BTreeMap<String, BTreeSet<pion::checks::Input>>,
    pub resolved: BTreeMap<String, BTreeSet<pion::checks::Input>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub build_files: BTreeMap<String, crate::verification::BuildFiles>,
}

impl Guarantees {
    pub fn new(rules: &[crate::policy::Finding], checks: &[crate::verification::Job]) -> Self {
        let mut g = Self::default();
        for finding in rules {
            let mut rule = finding.rule.clone();
            rule.except.sort();
            rule.except.dedup();
            if finding.sources > 0 && finding.targets > 0 {
                g.active.insert(rule.id.clone());
            }
            g.boundaries.insert(rule.id.clone(), rule);
        }
        for job in checks {
            let inputs = job.inputs.iter().map(|d| d.input.clone()).collect();
            let resolved = job
                .inputs
                .iter()
                .filter(|d| d.available && (d.input.symbol.is_none() || d.functions.len() == 1))
                .map(|d| d.input.clone())
                .collect();
            if !job.build_files.paths.is_empty() {
                g.build_files
                    .insert(job.id.clone(), job.build_files.clone());
            }
            g.inputs.insert(job.id.clone(), inputs);
            g.resolved.insert(job.id.clone(), resolved);
        }
        g
    }
}

pub struct Evidence<'a> {
    pub lookup: &'a Lookup<'a>,
    pub inputs: &'a [Input],
    pub routines: BTreeMap<usize, &'a Routine>,
    pub functions: &'a BTreeMap<usize, Metrics>,
    pub trace: Option<&'a Comparison>,
    pub survivors: BTreeMap<usize, usize>,
    pub policies: BTreeMap<String, usize>,
    pub invariants: BTreeMap<String, String>,
    pub guarantees: Guarantees,
}

pub fn analyze(
    graph: &Insights,
    catalog: &Catalog,
    evidence: Evidence<'_>,
    options: &DesignOptions,
) -> Result<Design, Failure> {
    let mut profiles = BTreeMap::new();
    for (&id, r) in &evidence.routines {
        let p = &evidence.functions[&id];
        profiles.insert(
            id,
            Profile {
                declaration: r.declaration.clone(),
                identity: r.facts.identity.clone(),
                body: r.facts.body.clone(),
                size: r.facts.size,
                visibility: r.facts.visibility,
                complexity: r.complexity,
                tests: p.test_witnesses.len(),
                dependents: graph.symbols[id].dependents.len(),
                observed: evidence
                    .trace
                    .and_then(|t| t.nodes.get(&id))
                    .map(|o| o.tests.len()),
                survivors: evidence.survivors.get(&id).copied().unwrap_or_default(),
            },
        );
    }
    let (resources, unresolved) =
        data::collect(graph, evidence.lookup, &evidence.routines, evidence.inputs);
    let mut digest = Sha256::new();
    // IDs are local to a graph. Bind proposals to its complete symbol order,
    // sites and parsed functions, independent of optional runtime samples.
    serde_json::to_writer(&mut digest, &(&graph.symbols, &resources))?;
    for (&id, p) in &profiles {
        serde_json::to_writer(&mut digest, &(id, &p.identity, p.visibility))?;
    }
    let revision = format!("{:x}", digest.finalize());
    let groups = roles::groups(
        graph,
        &profiles,
        &resources,
        &revision,
        options.suggestions.as_deref(),
        options.responsibilities.as_deref(),
    )?;
    let (modules, connections, large_resources) = metrics::measure(
        graph,
        catalog,
        &profiles,
        &resources,
        &groups,
        evidence.trace,
    );
    let mut bodies = BTreeMap::<_, usize>::new();
    for p in profiles.values().filter(|p| p.size >= 40) {
        *bodies.entry(&p.body).or_default() += 1;
    }
    let totals = Totals {
        functions: profiles.len(),
        disconnected: modules.iter().filter(|m| m.components.len() > 1).count(),
        shared_bodies: bodies.values().filter(|&&n| n > 1).count(),
        public_functions: modules.iter().map(|m| m.exposed).sum(),
        mixed_roles: modules.iter().filter(|m| m.roles.len() > 1).count(),
        implicit_pairs: connections.iter().filter(|p| p.implicit()).count(),
        untested: modules.iter().map(|m| m.untested).sum(),
        survivors: profiles.values().map(|p| p.survivors).sum(),
        violations: evidence.policies.values().sum(),
        unmatched: evidence
            .functions
            .values()
            .filter(|m| !m.test_code)
            .count()
            .saturating_sub(profiles.len()),
    };
    Ok(Design {
        revision,
        profiles,
        modules,
        packages: metrics::packages(catalog),
        resources,
        unresolved,
        large_resources,
        connections,
        domain_links: domains::links(graph, &groups),
        groups,
        totals,
        policies: evidence.policies,
        invariants: evidence.invariants,
        guarantees: evidence.guarantees,
    })
}
