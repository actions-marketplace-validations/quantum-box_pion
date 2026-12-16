//! Project concrete references onto responsibilities accepted by a reviewer.
//! Retain an actual witness for every pair. The direction is caller to callee.
use super::roles::Group;
use pion::symbols::insights::Insights;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Link {
    pub from: String,
    pub to: String,
    pub references: usize,
    pub caller: usize,
    pub callee: usize,
}

pub fn links(graph: &Insights, groups: &[Group]) -> Vec<Link> {
    let mut domain = BTreeMap::<_, BTreeSet<_>>::new();
    for g in groups
        .iter()
        .filter(|g| g.origin == "reviewed" && !g.rejected)
    {
        for &id in &g.members {
            domain.entry(id).or_default().insert(&g.id);
        }
    }
    let mut links = BTreeMap::new();
    for (&callee, targets) in &domain {
        for &caller in &graph.symbols[callee].dependents {
            let Some(sources) = domain.get(&caller) else {
                continue;
            };
            // A shared assignment by itself is not a boundary crossing.
            for from in sources.difference(targets) {
                for to in targets.difference(sources) {
                    let link = links.entry((from, to)).or_insert_with(|| Link {
                        from: (*from).clone(),
                        to: (*to).clone(),
                        caller,
                        callee,
                        references: 0,
                    });
                    link.references += 1;
                }
            }
        }
    }
    links.into_values().collect()
}
