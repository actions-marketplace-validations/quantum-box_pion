//! Workspace-wide review of the same static references used for selection.
//!
//! File dependencies need a source site on both sides. Test paths can also
//! pass through inferred edges, such as an impl linked to a trait method.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::{ReferenceGraph, SymbolId, bracket_group};
use crate::RepoPath;
use crate::scenario::{self, Scenario};
use crate::scip::Position;

mod cycles;
mod history;
mod report;

pub use report::*;

type Sites<'a> = BTreeMap<&'a SymbolId, Option<(usize, Position)>>;
type Ids<'a> = BTreeMap<&'a SymbolId, usize>;

/// Resolve source positions to the IDs of this particular review. Keep the
/// original identity, never join two symbols by display name.
pub struct Lookup<'a> {
    source: &'a ReferenceGraph,
    ids: Ids<'a>,
}

impl Lookup<'_> {
    /// Whether reference columns are UTF-8 byte offsets, as in rust-analyzer's SCIP.
    pub fn uses_byte_columns(&self) -> bool {
        !self.source.character_columns
    }

    pub fn references(&self, path: &RepoPath) -> impl Iterator<Item = (Position, usize)> {
        self.source
            .files
            .get(path)
            .into_iter()
            .flat_map(|file| &file.references)
            .filter_map(|r| Some((r.range.start, *self.ids.get(&r.symbol)?)))
    }
}

/// Labels are for display only. Identity and traversal always use the
/// original symbol, even if two definitions have the same Rust spelling.
fn label(symbol: &SymbolId) -> String {
    if !symbol.as_str().starts_with("rust-analyzer ") {
        return symbol.to_string();
    }
    let text = symbol.to_string();
    let path = text.trim_end_matches(['.', '#']);
    if let Some((module, implementation)) = path.rsplit_once("impl#")
        && let Some((ty, rest)) = bracket_group(implementation)
    {
        let module = module.replace('/', "::");
        let ty = ty.trim_matches('`');
        if let Some((trait_name, method)) = bracket_group(rest) {
            let trait_name = trait_name.trim_matches('`');
            return format!("{module}<{ty} as {trait_name}>::{method}");
        }
        return format!("{module}{ty}::{rest}");
    }
    path.replace(['/', '#'], "::")
}

impl ReferenceGraph {
    /// Review all indexed definitions, including unchanged ones. Uses all
    /// reference levels, just as a default plan does. This never runs tests.
    pub fn insights(&self, scenarios: &[Scenario]) -> Insights {
        self.insights_with_lookup(scenarios).0
    }

    /// Also retain the join between source occurrences and the review graph.
    pub fn insights_with_lookup(&self, scenarios: &[Scenario]) -> (Insights, Lookup<'_>) {
        let mut sites = Sites::new();
        let mut conflicts = BTreeMap::new();
        let mut files = Vec::with_capacity(self.files.len());
        for (id, (path, file)) in self.files.iter().enumerate() {
            files.push(File {
                path: path.clone(),
                incoming: 0,
                dependencies: Vec::new(),
                changes: None,
            });
            for definition in &file.definitions {
                let site = (id, definition.name.start);
                let known = sites.entry(&definition.symbol).or_insert(Some(site));
                if *known != Some(site) {
                    // A duplicated identity cannot justify a jump or a file edge.
                    let all = conflicts
                        .entry(&definition.symbol)
                        .or_insert_with(BTreeSet::new);
                    all.extend(known.take());
                    all.insert(site);
                }
            }
        }
        let ambiguous_symbols = conflicts
            .into_iter()
            .map(|(name, places)| AmbiguousSymbol {
                name: label(name),
                sites: places
                    .into_iter()
                    .map(|(file, position)| Site {
                        path: files[file].path.clone(),
                        line: position.line.saturating_add(1),
                    })
                    .collect(),
            })
            .collect();
        let edges = self.file_edges(&sites, &mut files);
        let cycles = cycles::find(&files, &edges);
        for (file, outgoing) in files.iter_mut().zip(edges) {
            file.dependencies = outgoing.into_values().collect();
        }
        let (symbols, functions, ids) = self.check_paths(&sites, &files, scenarios);
        files.sort_by_key(|file| Reverse(file.incoming));
        (
            Insights {
                files,
                cycles,
                tests: symbols.iter().filter(|s| s.test.is_some()).count(),
                symbols,
                functions,
                scenarios: scenarios.len(),
                untraced_scenarios: scenarios.iter().filter(|s| s.untraced).count(),
                scenario_diagnostics: scenario::diagnostics(scenarios),
                ambiguous_symbols,
                unrecorded: self.unrecorded.clone(),
                history: None,
            },
            Lookup { source: self, ids },
        )
    }

    fn file_edges(&self, sites: &Sites<'_>, files: &mut [File]) -> Vec<BTreeMap<usize, Edge>> {
        let mut edges = vec![];
        for (from, file) in self.files.values().enumerate() {
            let mut outgoing = BTreeMap::new();
            for reference in &file.references {
                let Some(&Some((to, position))) = sites.get(&reference.symbol) else {
                    continue;
                };
                if from == to {
                    continue;
                }
                // References are in source order. One concrete witness for
                // each ordered file pair is enough to explain any cycle.
                outgoing.entry(to).or_insert_with(|| {
                    files[to].incoming += 1;
                    Edge {
                        reference: Site {
                            path: files[from].path.clone(),
                            line: reference.range.start.line.saturating_add(1),
                        },
                        definition: Site {
                            path: files[to].path.clone(),
                            line: position.line.saturating_add(1),
                        },
                        symbol: label(&reference.symbol),
                    }
                });
            }
            edges.push(outgoing);
        }
        edges
    }

    fn check_paths<'a>(
        &'a self,
        sites: &Sites<'a>,
        files: &[File],
        scenarios: &[Scenario],
    ) -> (Vec<Symbol>, Vec<usize>, Ids<'a>) {
        let edges = [
            &self.dependents,
            &self.registration_dependents,
            &self.metadata_dependents,
            &self.metadata_consumers,
        ];
        // Compiler-generated items can sit between two located definitions.
        // Keep these intermediate nodes, but do not rank them as source.
        let mut names: BTreeSet<_> = sites.keys().copied().chain(self.tests.keys()).collect();
        for map in edges {
            names.extend(map.values().flatten());
        }
        // A duplicate identity must not splice unrelated callers together.
        names.retain(|name| !matches!(sites.get(name), Some(None)));
        let ids: BTreeMap<_, _> = names
            .into_iter()
            .enumerate()
            .map(|(id, s)| (s, id))
            .collect();
        let mut symbols = Vec::with_capacity(ids.len());
        let mut dependencies = vec![Vec::new(); ids.len()];
        let mut tests = Vec::new();
        for (&name, &id) in &ids {
            let site = sites
                .get(name)
                .copied()
                .flatten()
                .map(|(file, position)| Site {
                    path: files[file].path.clone(),
                    line: position.line.saturating_add(1),
                });
            let test = self.tests.get(name).map(|case| {
                tests.push(id);
                case.name.as_ref().map_or_else(
                    || name.to_string(),
                    |test| format!("{}::{test}", case.package),
                )
            });
            let dependents: BTreeSet<_> = edges
                .iter()
                .flat_map(|map| map.get(name).into_iter().flatten())
                .filter(|&dependent| dependent != name)
                .filter_map(|dependent| ids.get(dependent).copied())
                .collect();
            for &dependent in &dependents {
                dependencies[dependent].push(id);
            }
            symbols.push(Symbol {
                name: label(name),
                site,
                dependents: dependents.into_iter().collect(),
                test,
                scenario: None,
                scenarios: Vec::new(),
                next_test: None,
                next_scenario: None,
            });
        }
        let mut handlers = BTreeSet::new();
        for scenario in scenarios {
            // A broad fallback or a route registration does not establish
            // that any particular function is exercised by this request.
            for handler in &scenario.handlers {
                if let Some(&id) = ids.get(handler) {
                    handlers.insert(id);
                    symbols[id].scenarios.push(scenario.path.clone());
                    let root = &mut symbols[id].scenario;
                    if root.as_ref().is_none_or(|known| &scenario.path < known) {
                        *root = Some(scenario.path.clone());
                    }
                }
            }
        }
        for &id in &handlers {
            symbols[id].scenarios.sort();
            symbols[id].scenarios.dedup();
        }
        // rustc's generated test runner is a main at the start of the
        // crate that references the test descriptors. A real main can be
        // on line one too, so require the descriptor edge as evidence.
        let runners: BTreeSet<_> = tests
            .iter()
            .flat_map(|&id| symbols[id].dependents.iter().copied())
            .filter(|&id| {
                symbols[id].name.ends_with("::main")
                    && symbols[id].site.as_ref().is_some_and(|site| site.line == 1)
            })
            .collect();
        for (id, next) in nearest(&dependencies, tests) {
            symbols[id].next_test = Some(next);
        }
        for (id, next) in nearest(&dependencies, handlers) {
            symbols[id].next_scenario = Some(next);
        }
        let mut functions: Vec<_> = self
            .callables
            .values()
            .flatten()
            .filter_map(|name| ids.get(name).copied())
            .filter(|&id| {
                let symbol = &symbols[id];
                // rustc gives the #[test] descriptor the original name and
                // disambiguates its callable body with a numeric suffix.
                let test_body = symbol.name.rsplit_once('#').is_some_and(|(base, suffix)| {
                    suffix.parse::<u32>().is_ok()
                        && symbol.dependents.iter().any(|&dependent| {
                            symbols[dependent].test.is_some() && symbols[dependent].name == base
                        })
                });
                symbol.test.is_none()
                    && !test_body
                    && !runners.contains(&id)
                    && symbol.site.is_some()
            })
            .collect();
        functions.sort_unstable_by_key(|&id| (Reverse(symbols[id].dependents.len()), id));
        functions.dedup();
        (symbols, functions, ids)
    }
}

/// A multi-source BFS from checks towards their dependencies. Every saved
/// pointer leads one step closer to a root, even in recursive call graphs.
fn nearest(
    dependencies: &[Vec<usize>],
    roots: impl IntoIterator<Item = usize>,
) -> Vec<(usize, usize)> {
    let mut queue: VecDeque<_> = roots.into_iter().collect();
    let mut visited = vec![false; dependencies.len()];
    for &id in &queue {
        visited[id] = true;
    }
    let mut hops = Vec::new();
    while let Some(current) = queue.pop_front() {
        for &dependency in &dependencies[current] {
            if !visited[dependency] {
                visited[dependency] = true;
                queue.push_back(dependency);
                hops.push((dependency, current));
            }
        }
    }
    hops
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RepoPath;
    use crate::scip::Range;
    use crate::symbols::{Definition, FileSymbols, Reference};

    #[test]
    fn labels_preserve_brackets_in_types_and_rustc_disambiguators() {
        let name = "rust-analyzer cargo api 1.0 lib/impl#[`[u8; 4]`][AsRef]as_ref().";
        assert_eq!(
            label(&SymbolId(name.into())),
            "api::lib::<[u8; 4] as AsRef>::as_ref()"
        );
        assert_eq!(
            label(&SymbolId("api::{impl#0}::run".into())),
            "api::{impl#0}::run"
        );
    }

    #[test]
    fn nearest_checks_share_tails_without_looping_or_overwriting_a_root() {
        let dependencies = [
            vec![1, 2, 4],
            vec![2, 3],
            vec![1, 3],
            vec![3],
            vec![3],
            vec![],
        ];
        assert_eq!(nearest(&dependencies, [0, 4]), [(1, 0), (2, 0), (3, 4)]);
        assert!(nearest(&dependencies, []).is_empty());
    }

    fn file(name: &str, mentions: &[(&str, u32)]) -> FileSymbols {
        let at = |line| {
            let start = Position { line, column: 0 };
            Range { start, end: start }
        };
        FileSymbols {
            definitions: vec![Definition {
                symbol: SymbolId(name.into()),
                name: at(1),
                item: at(1),
            }],
            references: mentions
                .iter()
                .map(|&(target, line)| Reference {
                    symbol: SymbolId(target.into()),
                    range: at(line),
                    callable: true,
                })
                .collect(),
        }
    }

    #[test]
    fn cycles_have_source_witnesses_and_never_depend_on_an_ambiguous_site() {
        let path = |s| RepoPath::parse(s).unwrap();
        let mut graph = ReferenceGraph::default();
        graph.files.insert(
            path("a.rs"),
            file("a", &[("a", 2), ("b", 4), ("b", 5), ("external", 6)]),
        );
        graph.files.insert(path("b.rs"), file("b", &[("a", 8)]));
        let report = graph.insights(&[]);
        assert_eq!(report.cycles.len(), 1);
        assert_eq!(report.files[0].incoming, 1);
        let example = &report.cycles[0].example;
        assert_eq!(example.len(), 2);
        assert_eq!(report.files[0].dependencies, example[..1]);
        assert_eq!(report.files[1].dependencies, example[1..]);
        assert_eq!(example[0].symbol, "b");
        assert_eq!(
            example[0].reference,
            Site {
                path: path("a.rs"),
                line: 5
            }
        );
        assert_eq!(
            example[0].definition,
            Site {
                path: path("b.rs"),
                line: 2
            }
        );
        assert_eq!(
            example[1].reference,
            Site {
                path: path("b.rs"),
                line: 9
            }
        );
        assert_eq!(example[1].definition.path, path("a.rs"));
        graph.files.insert(path("c.rs"), file("b", &[]));
        graph.affects(&SymbolId("a".into()), &SymbolId("b".into()));
        graph.affects(&SymbolId("b".into()), &SymbolId("a".into()));
        let report = graph.insights(&[]);
        assert_eq!(report.ambiguous_symbols.len(), 1);
        let duplicate = &report.ambiguous_symbols[0];
        assert_eq!(duplicate.name, "b");
        assert_eq!(duplicate.sites.len(), 2);
        assert_eq!(duplicate.sites[0].path, path("b.rs"));
        assert_eq!(duplicate.sites[1].path, path("c.rs"));
        assert_eq!(report.symbols.len(), 1);
        assert!(report.symbols[0].dependents.is_empty());
        assert!(report.cycles.is_empty());
        assert!(report.files[0].dependencies.is_empty());
    }

    #[test]
    fn every_direct_dependency_keeps_its_first_source_example_even_without_a_cycle() {
        let path = |s| RepoPath::parse(s).unwrap();
        let mut graph = ReferenceGraph::default();
        graph
            .files
            .insert(path("lib.rs"), file("lib", &[("z", 4), ("a", 7), ("a", 8)]));
        graph.files.insert(path("a.rs"), file("a", &[]));
        graph.files.insert(path("z.rs"), file("z", &[]));
        let report = graph.insights(&[]);
        assert!(report.cycles.is_empty());
        let file = report
            .files
            .iter()
            .find(|file| file.path == path("lib.rs"))
            .unwrap();
        assert!(file.depends_on(&path("z.rs")));
        assert_eq!(file.dependencies.len(), 2);
        let first = &file.dependencies[0];
        assert_eq!(first.symbol, "a");
        assert_eq!(first.reference.path, file.path);
        assert_eq!(first.reference.line, 8);
        assert_eq!(first.definition.path, path("a.rs"));
        assert_eq!(first.definition.line, 2);
    }
}
