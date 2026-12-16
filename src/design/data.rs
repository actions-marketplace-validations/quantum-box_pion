//! Treat a resource as a node, rather than materializing every pair of
//! readers and writers. A write and a read are not proof of execution order.
use pion::RepoPath;
use pion::symbols::insights::{Insights, Lookup, Site};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

use crate::source::{Input, Routine, facts::Mode};

#[derive(Debug, Serialize)]
pub struct Resource {
    pub name: String,
    pub kind: &'static str,
    pub field: Option<usize>,
    pub target: Option<RepoPath>,
    pub uses: Vec<Access>,
}

#[derive(Debug, Serialize)]
pub struct Access {
    pub function: usize,
    pub line: u32,
    pub mode: Mode,
}

#[derive(Debug, Serialize)]
pub struct Unresolved {
    pub function: usize,
    pub line: u32,
    pub member: String,
    pub mode: Mode,
}

impl Resource {
    pub fn site<'a>(&self, graph: &'a Insights) -> Option<&'a Site> {
        graph.symbols[self.field?].site.as_ref()
    }
}

pub fn collect(
    graph: &Insights,
    lookup: &Lookup<'_>,
    functions: &BTreeMap<usize, &Routine>,
    inputs: &[Input],
) -> (Vec<Resource>, Vec<Unresolved>) {
    let mut per_file = BTreeMap::<_, Vec<_>>::new();
    let mut owners = BTreeMap::<_, Option<usize>>::new();
    for (&id, routine) in functions {
        let path = &graph.symbols[id].site.as_ref().unwrap().path;
        per_file.entry(path).or_default().push((id, routine));
        owners
            .entry((path, routine.line))
            .and_modify(|v| *v = None)
            .or_insert(Some(id));
    }
    let mut fields = BTreeMap::new();
    let mut unresolved = vec![];
    for (path, items) in per_file {
        let mut refs = BTreeMap::<_, BTreeSet<_>>::new();
        for (position, id) in lookup.references(path) {
            if graph.symbols[id].site.is_some() {
                refs.entry(position).or_default().insert(id);
            }
        }
        for (function, routine) in items {
            for f in &routine.facts.accesses {
                let line = f.at.line + 1;
                let mut matches = refs
                    .get(&f.at)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|&id| {
                        let symbol = &graph.symbols[id];
                        symbol.name.rsplit("::").next().is_some_and(|s| {
                            s.trim_start_matches("r#") == f.name.trim_start_matches("r#")
                        }) && symbol.dependents.binary_search(&function).is_ok()
                    });
                let (Some(id), None) = (matches.next(), matches.next()) else {
                    unresolved.push(Unresolved {
                        function,
                        line,
                        member: f.name.clone(),
                        mode: f.mode,
                    });
                    continue;
                };
                fields
                    .entry(id)
                    .or_insert_with(|| Resource {
                        name: graph.symbols[id].name.clone(),
                        kind: "field",
                        field: Some(id),
                        target: None,
                        uses: vec![],
                    })
                    .uses
                    .push(Access {
                        function,
                        line,
                        mode: f.mode,
                    });
            }
        }
    }
    let resources = fields
        .into_values()
        .chain(external(inputs, &owners))
        .collect();
    (resources, unresolved)
}

fn external(
    inputs: &[Input],
    owners: &BTreeMap<(&RepoPath, u32), Option<usize>>,
) -> impl Iterator<Item = Resource> {
    let mut external = BTreeMap::new();
    for input in inputs {
        let Some(line) = input.owner_line else {
            continue;
        };
        let Some(&Some(function)) = owners.get(&(&input.site.path, line)) else {
            continue;
        };
        let (kind, name, mode) = match input.kind {
            "environment" => ("environment", input.name.clone(), Mode::Read),
            "include" | "sql" | "file" | "file_write" if input.target.is_some() => (
                "file",
                input.target.as_ref().unwrap().to_string(),
                if input.kind == "file_write" {
                    Mode::Write
                } else {
                    Mode::Read
                },
            ),
            _ => continue,
        };
        external
            .entry((kind, name.clone()))
            .or_insert_with(|| Resource {
                name,
                kind,
                field: None,
                target: input.target.clone(),
                uses: vec![],
            })
            .uses
            .push(Access {
                function,
                line: input.site.line,
                mode,
            });
    }
    external.into_values()
}
