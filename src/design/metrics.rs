//! Cohesion is the share of function pairs connected within a file through
//! references or access to the same resolved field. Production code only.
//! A common callee outside the file (e.g. logging) creates no such link.
use pion::RepoPath;
use pion::symbols::insights::Insights;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::{data::Resource, profile::Profile, roles::Group};
use crate::catalog::Catalog;
use crate::observed::Comparison;
use crate::source::facts::Visibility;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Module {
    pub path: String,
    pub package: String,
    pub components: Vec<Vec<usize>>,
    pub roles: BTreeSet<String>,
    pub cohesion_percent: Option<usize>,
    /// Similarity of structural vectors, independent of connected components.
    #[serde(default)]
    pub structural_similarity_percent: Option<usize>,
    #[serde(default)]
    pub vector_functions: usize,
    /// Stable local reference features. Excludes revision-local IDs and
    /// corpus weights so unrelated edits do not create trend entries.
    #[serde(default)]
    pub structural_fingerprint: Option<String>,
    pub outgoing: usize,
    pub incoming: usize,
    pub impact: usize,
    pub truncated: bool,
    pub exposed: usize,
    pub foreign_fields: usize,
    pub complexity: usize,
    pub untested: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Connection {
    pub left: String,
    pub right: String,
    pub left_uses_right: bool,
    pub right_uses_left: bool,
    pub observed_calls: u64,
    pub command_calls: u64,
    pub shared_resources: Vec<usize>,
    pub history_pair: Option<usize>,
}

impl Connection {
    pub fn implicit(&self) -> bool {
        !self.left_uses_right
            && !self.right_uses_left
            && (self.history_pair.is_some()
                || self.observed_calls > 0
                || !self.shared_resources.is_empty())
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Package {
    pub name: String,
    pub dependencies: BTreeSet<String>,
    pub affected: BTreeSet<String>,
}

fn closure<'a>(
    root: &'a str,
    reverse: &BTreeMap<&'a str, BTreeSet<&'a str>>,
    limit: usize,
) -> (BTreeSet<&'a str>, bool) {
    let mut reached = BTreeSet::new();
    let mut queue = VecDeque::from([root]);
    while let Some(node) = queue.pop_front() {
        if let Some(neighbors) = reverse.get(node) {
            for &next in neighbors {
                if next != root && !reached.contains(next) {
                    if reached.len() == limit {
                        return (reached, true);
                    }
                    reached.insert(next);
                    queue.push_back(next);
                }
            }
        }
    }
    (reached, false)
}

pub fn packages(catalog: &Catalog) -> Vec<Package> {
    let dirs = catalog.directories();
    let mut reverse = BTreeMap::<_, BTreeSet<_>>::new();
    let mut packages = vec![];
    for p in &catalog.packages {
        let mut dependencies = BTreeSet::new();
        for d in &p.dependencies {
            if let Some(&i) = d.path.as_ref().and_then(|path| dirs.get(path.as_path())) {
                let name = catalog.packages[i].name.as_str();
                if name != p.name.as_str() {
                    dependencies.insert(name.to_owned());
                    reverse.entry(name).or_default().insert(p.name.as_str());
                }
            }
        }
        packages.push(Package {
            name: p.name.to_string(),
            dependencies,
            ..Default::default()
        });
    }
    for p in &mut packages {
        p.affected = closure(&p.name, &reverse, usize::MAX)
            .0
            .into_iter()
            .map(String::from)
            .collect();
    }
    packages
}

fn path(graph: &Insights, id: usize) -> &RepoPath {
    &graph.symbols[id].site.as_ref().unwrap().path
}

#[derive(Default)]
struct Links<'a> {
    pairs: BTreeMap<(&'a RepoPath, &'a RepoPath), Connection>,
    reverse: BTreeMap<&'a str, BTreeSet<&'a str>>,
    outgoing: BTreeMap<&'a RepoPath, BTreeSet<&'a RepoPath>>,
}

impl<'a> Links<'a> {
    fn pair(&mut self, a: &'a RepoPath, b: &'a RepoPath) -> &mut Connection {
        let (left, right) = (a.min(b), a.max(b));
        self.pairs
            .entry((left, right))
            .or_insert_with(|| Connection {
                left: left.to_string(),
                right: right.to_string(),
                ..Default::default()
            })
    }

    fn reference(&mut self, from: &'a RepoPath, to: &'a RepoPath) {
        self.outgoing.entry(from).or_default().insert(to);
        self.reverse
            .entry(to.as_path().as_str())
            .or_default()
            .insert(from.as_path().as_str());
        let c = self.pair(from, to);
        if from < to {
            c.left_uses_right = true
        } else {
            c.right_uses_left = true
        }
    }
}

#[derive(Default)]
struct Family(BTreeMap<usize, usize>);

impl Family {
    fn root(&mut self, mut id: usize) -> usize {
        let mut node = id;
        while let Some(&next) = self.0.get(&node) {
            node = next
        }
        while let Some(next) = self.0.get_mut(&id) {
            id = *next;
            *next = node;
        }
        node
    }
    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        if a != b {
            self.0.insert(a.max(b), a.min(b));
        }
    }
}

fn pairs(n: usize) -> u64 {
    n as u64 * (n.saturating_sub(1) as u64) / 2
}

pub fn measure(
    graph: &Insights,
    catalog: &Catalog,
    profiles: &BTreeMap<usize, Profile>,
    resources: &[Resource],
    groups: &[Group],
    trace: Option<&Comparison>,
) -> (Vec<Module>, Vec<Connection>, usize) {
    let mut facts = Facts::default();
    facts.references(graph, profiles);
    let large_resources = facts.resources(graph, resources);
    facts.ownership(graph, groups);
    facts.observations(graph, trace);
    let modules = facts.modules(graph, catalog, profiles);
    (
        modules,
        facts.links.pairs.into_values().collect(),
        large_resources,
    )
}

#[derive(Default)]
struct Facts<'a> {
    links: Links<'a>,
    union: Family,
    foreign: BTreeMap<&'a RepoPath, BTreeSet<usize>>,
    roles: BTreeMap<&'a RepoPath, BTreeSet<String>>,
}

impl<'a> Facts<'a> {
    fn references(&mut self, graph: &'a Insights, profiles: &BTreeMap<usize, Profile>) {
        for f in &graph.files {
            for edge in &f.dependencies {
                self.links.reference(&f.path, &edge.definition.path);
            }
        }
        for &id in profiles.keys() {
            for caller in &graph.symbols[id].dependents {
                if profiles.contains_key(caller) && path(graph, id) == path(graph, *caller) {
                    self.union.join(id, *caller)
                }
            }
        }
    }

    fn resources(&mut self, graph: &'a Insights, resources: &[Resource]) -> usize {
        let mut large_resources = 0;
        for (index, resource) in resources.iter().enumerate() {
            let mut owners = BTreeMap::<_, usize>::new();
            for a in &resource.uses {
                let file = path(graph, a.function);
                if let Some(def) = resource.site(graph) {
                    if &def.path != file {
                        self.foreign.entry(file).or_default().insert(index);
                    }
                    if let Some(&first) = owners.get(file) {
                        self.union.join(first, a.function);
                    }
                }
                owners.insert(file, a.function);
            }
            // A popular common resource must not produce an unbounded clique.
            // Its complete list of uses is always available via the resource node.
            if owners.len() > 32 {
                large_resources += 1;
                continue;
            }
            for (i, &a) in owners.keys().enumerate() {
                for &b in owners.keys().skip(i + 1) {
                    self.links.pair(a, b).shared_resources.push(index);
                }
            }
        }

        large_resources
    }

    fn ownership(&mut self, graph: &'a Insights, groups: &[Group]) {
        for group in groups
            .iter()
            .filter(|g| g.origin == "reviewed" && !g.rejected)
        {
            for &id in &group.members {
                self.roles
                    .entry(path(graph, id))
                    .or_default()
                    .insert(group.id.clone());
            }
        }
    }

    fn observations(&mut self, graph: &'a Insights, trace: Option<&Comparison>) {
        if let Some(h) = &graph.history {
            for (id, p) in h.pairs.iter().enumerate() {
                self.links.pair(&p.left, &p.right).history_pair = Some(id);
            }
        }
        if let Some(sample) = trace {
            for link in sample.links.iter().filter(|l| l.observed.hits > 0) {
                let (a, b) = (path(graph, link.caller), path(graph, link.callee));
                if a == b {
                    continue;
                }
                let pair = self.links.pair(a, b);
                pair.observed_calls = pair.observed_calls.saturating_add(link.observed.hits);
                if link.via_command {
                    pair.command_calls = pair.command_calls.saturating_add(link.observed.hits)
                }
            }
        }
    }

    fn modules(
        &mut self,
        graph: &'a Insights,
        catalog: &Catalog,
        profiles: &BTreeMap<usize, Profile>,
    ) -> Vec<Module> {
        let mut components = BTreeMap::<_, BTreeMap<usize, Vec<usize>>>::new();
        for &id in profiles.keys() {
            components
                .entry(path(graph, id))
                .or_default()
                .entry(self.union.root(id))
                .or_default()
                .push(id);
        }
        let dirs = catalog.directories();
        let mut modules = vec![];
        for (file, parts) in components {
            let name = file.as_path().as_str();
            let (impact, truncated) = closure(name, &self.links.reverse, 1024);
            let package = catalog
                .workspace_root
                .join(file.as_path())
                .ancestors()
                .skip(1)
                .find_map(|dir| dirs.get(dir))
                .map(|i| catalog.packages[*i].name.to_string())
                .unwrap_or_default();
            let mut module = Module {
                path: file.to_string(),
                package,
                incoming: self.links.reverse.get(name).map_or(0, BTreeSet::len),
                outgoing: self.links.outgoing.get(file).map_or(0, BTreeSet::len),
                impact: impact.len(),
                truncated,
                roles: self.roles.remove(file).unwrap_or_default(),
                components: parts.into_values().collect(),
                foreign_fields: self.foreign.get(file).map_or(0, BTreeSet::len),
                ..Default::default()
            };
            let mut n = 0;
            for &id in module.components.iter().flatten() {
                n += 1;
                let profile = &profiles[&id];
                module.exposed += usize::from(profile.visibility == Visibility::Public);
                module.complexity += profile.complexity;
                module.untested += usize::from(profile.tests == 0);
            }
            let connected: u64 = module.components.iter().map(|v| pairs(v.len())).sum();
            module.cohesion_percent = (n > 1).then(|| (100 * connected / pairs(n)) as usize);
            modules.push(module);
        }

        modules
    }
}
