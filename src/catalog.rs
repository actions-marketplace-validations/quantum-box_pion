//! Workspace members and their Cargo targets. Both review surfaces use
//! `metadata --no-deps`, so a report never has to resolve external crates.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::process::Command;

use camino::{Utf8Path, Utf8PathBuf};
use pion::{
    PackageName, RepoPath,
    scip::{Document, Index, Range},
};
use serde::Deserialize;

use crate::cli::Failure;

#[derive(Deserialize)]
pub(super) struct Catalog {
    pub workspace_root: Utf8PathBuf,
    workspace_members: BTreeSet<String>,
    pub packages: Vec<Package>,
}

#[derive(Deserialize)]
pub(super) struct Package {
    id: String,
    pub name: PackageName,
    pub manifest_path: Utf8PathBuf,
    pub dependencies: Vec<Dependency>,
    pub targets: Vec<Target>,
}

#[derive(Deserialize)]
pub(super) struct Target {
    pub name: String,
    pub kind: Vec<String>,
    pub src_path: Utf8PathBuf,
}

#[derive(Deserialize)]
pub(super) struct Dependency {
    pub kind: Option<String>,
    pub path: Option<Utf8PathBuf>,
}

impl Catalog {
    pub fn load(manifest: &Utf8Path) -> Result<Self, Failure> {
        let output = Command::new("cargo")
            .args([
                "metadata",
                "--no-deps",
                "--format-version",
                "1",
                "--manifest-path",
            ])
            .arg(manifest)
            .output()?;
        if !output.status.success() {
            return Err(format!(
                "cargo metadata: {}",
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        let mut catalog: Self = serde_json::from_slice(&output.stdout)?;
        catalog
            .packages
            .retain(|package| catalog.workspace_members.contains(&package.id));
        catalog
            .packages
            .sort_by(|a, b| (&a.name, &a.manifest_path).cmp(&(&b.name, &b.manifest_path)));
        Ok(catalog)
    }

    pub fn directories(&self) -> BTreeMap<&Utf8Path, usize> {
        self.packages
            .iter()
            .enumerate()
            .map(|(index, package)| {
                (
                    package.manifest_path.parent().expect("absolute manifest"),
                    index,
                )
            })
            .collect()
    }

    /// Match a source to its nearest Cargo manifest. Nested fixtures and
    /// independent workspaces are copied intact but never edited or counted.
    pub fn sources<'a>(
        &'a self,
        files: &'a [RepoPath],
    ) -> impl Iterator<Item = (&'a RepoPath, &'a Package)> {
        let members = self.directories();
        let manifests: BTreeSet<_> = files
            .iter()
            .filter(|p| p.file_name() == Some("Cargo.toml"))
            .filter_map(|p| p.as_path().parent())
            .collect();
        files.iter().filter_map(move |file| {
            if file.as_path().extension() != Some("rs") || file.file_name() == Some("build.rs") {
                return None;
            }
            let dir = file
                .as_path()
                .ancestors()
                .skip(1)
                .find(|p| manifests.contains(p))?;
            let owner = members.get(self.workspace_root.join(dir).as_path())?;
            Some((file, &self.packages[*owner]))
        })
    }

    pub fn relative(&self, path: &Utf8Path) -> Option<RepoPath> {
        RepoPath::parse(path.strip_prefix(&self.workspace_root).ok()?.as_str()).ok()
    }

    pub fn test_targets(&self) -> BTreeMap<RepoPath, &str> {
        // One source can be compiled as several targets. In that case
        // the source alone cannot tell us which unit produced a definition.
        let mut roots = BTreeMap::new();
        for target in self.packages.iter().flat_map(|p| &p.targets) {
            if let Some(path) = self.relative(&target.src_path) {
                let test = target.kind.iter().any(|kind| kind == "test");
                roots
                    .entry(path)
                    .and_modify(|known| *known = None)
                    .or_insert(test.then_some(target.name.as_str()));
            }
        }
        roots
            .into_iter()
            .filter_map(|(path, name)| Some((path, name?)))
            .collect()
    }

    pub fn review_index(&self, path: &Utf8Path) -> Result<Index, Failure> {
        let mut index = Index::decode(&std::fs::read(path)?)?;
        scope_test_definitions(&mut index, &self.test_targets());
        for document in &mut index.documents {
            scope_local_items(document);
        }
        Ok(index)
    }
}

// rust-analyzer's SCIP package names do not include Cargo's integration
// test target. Distinct tests and their local helpers can therefore have
// byte-identical names. Rewrite only conflicting identities defined inside
// a known root, and only there. Never merge the callers of the two helpers.
// Leave the descriptors intact so the test filter and display name survive.
fn scope_test_definitions(index: &mut Index, roots: &BTreeMap<RepoPath, &str>) {
    if roots.is_empty() {
        return;
    }
    let duplicates = {
        let mut owners = HashMap::new();
        let mut conflicts = BTreeSet::new();
        for doc in &index.documents {
            for item in &doc.occurrences {
                if item.is_definition
                    && item.enclosing.is_some()
                    && item.symbol.starts_with("rust-analyzer ")
                    && let Some(prev) = owners.insert(item.symbol.as_str(), &doc.relative_path)
                    && prev != &doc.relative_path
                {
                    conflicts.insert(item.symbol.clone());
                }
            }
        }
        conflicts
    };
    for doc in &mut index.documents {
        let Ok(path) = RepoPath::parse(&doc.relative_path) else {
            continue;
        };
        let Some(target) = roots.get(&path) else {
            continue;
        };
        let names: HashMap<_, _> = doc
            .occurrences
            .iter()
            .filter_map(|item| {
                if !item.is_definition
                    || item.enclosing.is_none()
                    || !duplicates.contains(&item.symbol)
                {
                    return None;
                }
                Some((
                    item.symbol.clone(),
                    qualified(&item.symbol, &format!("test={target}"))?,
                ))
            })
            .collect();
        for item in &mut doc.occurrences {
            if let Some(qualified) = names.get(&item.symbol) {
                item.symbol.clone_from(qualified);
            }
        }
    }
}

fn qualified(symbol: &str, scope: &str) -> Option<String> {
    let mut parts = symbol.splitn(5, ' ');
    let (scheme, manager, package, version, rest) = (
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
    );
    Some(format!(
        "{scheme} {manager} {package} {version}@{scope} {rest}"
    ))
}

// SCIP can omit the containing function from the identity of a block-local
// const or item. Qualify only when every definition is in a distinct,
// nonoverlapping function. Nested/shadowed definitions remain ambiguous.
fn scope_local_items(doc: &mut Document) {
    let mut functions = Vec::new();
    let mut definitions = BTreeMap::<_, Vec<_>>::new();
    for item in &doc.occurrences {
        if !item.is_definition || !item.symbol.starts_with("rust-analyzer ") {
            continue;
        }
        if item.symbol.ends_with("().") {
            if let Some(body) = item.enclosing {
                functions.push(body);
            }
            continue;
        }
        definitions
            .entry(&item.symbol)
            .or_default()
            .push(item.range);
    }
    let mut resolved = HashMap::<String, Vec<Range>>::new();
    for (symbol, sites) in definitions {
        if sites.len() < 2 {
            continue;
        }
        let owners = sites
            .iter()
            .map(|site| {
                functions
                    .iter()
                    .filter(|f| f.encloses(site))
                    .max_by_key(|f| f.start)
                    .copied()
            })
            .collect::<Option<Vec<_>>>();
        if let Some(mut owners) = owners {
            owners.sort_by_key(|range| range.start);
            if owners.windows(2).all(|p| p[0].end <= p[1].start) {
                resolved.insert(symbol.clone(), owners);
            }
        }
    }
    if resolved.is_empty() {
        return;
    }
    for item in &mut doc.occurrences {
        if let Some(owners) = resolved.get(&item.symbol)
            && let Some(owner) = owners.iter().find(|o| o.encloses(&item.range))
            && let Some(name) = qualified(
                &item.symbol,
                &format!("local={}.{}", owner.start.line, owner.start.column),
            )
        {
            item.symbol = name;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pion::scip::{Occurrence, Position};
    #[test]
    fn scope_colliding_helpers_and_references_only_at_their_own_test_roots() {
        let range = Range {
            start: Position { line: 0, column: 0 },
            end: Position { line: 0, column: 2 },
        };
        let same = "rust-analyzer cargo app 0.1.0 helper().";
        let separate = "rust-analyzer cargo app 0.1.0 foo().";
        let item = |symbol: &str, def| Occurrence {
            range,
            symbol: symbol.into(),
            is_definition: def,
            enclosing: def.then_some(range),
        };
        let doc = |file: &str| Document {
            relative_path: file.into(),
            occurrences: vec![item(same, true), item(same, false), item(separate, false)],
        };
        let mut index = Index {
            documents: vec![
                doc("cases/one.rs"),
                doc("cases/two.rs"),
                Document {
                    relative_path: "src/lib.rs".into(),
                    occurrences: vec![item(separate, true), item(same, false)],
                },
            ],
        };
        let roots = BTreeMap::from([
            (RepoPath::parse("cases/one.rs").unwrap(), "one"),
            (RepoPath::parse("cases/two.rs").unwrap(), "two"),
        ]);
        scope_test_definitions(&mut index, &roots);
        for (d, name) in index.documents.iter().zip(["one", "two"]) {
            assert_eq!(
                d.occurrences[0].symbol,
                format!("rust-analyzer cargo app 0.1.0@test={name} helper().")
            );
            assert_eq!(d.occurrences[0].symbol, d.occurrences[1].symbol);
            assert_eq!(d.occurrences[2].symbol, separate);
        }
        assert_eq!(index.documents[2].occurrences[1].symbol, same);
        let before = index.clone();
        scope_test_definitions(&mut index, &roots);
        assert_eq!(index, before);
    }

    #[test]
    fn disjoint_functions_can_each_define_a_local_constant() {
        let range = |line, end| Range {
            start: Position { line, column: 0 },
            end: Position {
                line: end,
                column: 1,
            },
        };
        let item = |name: &str, line, end: Option<u32>| Occurrence {
            range: range(line, line),
            symbol: format!("rust-analyzer cargo app 1.0.0 {name}"),
            is_definition: end.is_some(),
            enclosing: end.map(|n| range(line, n)),
        };
        let mut file = Document {
            relative_path: "src/lib.rs".into(),
            occurrences: vec![
                item("first().", 1, Some(6)),
                item("N.", 2, Some(2)),
                item("N.", 3, None),
                item("second().", 7, Some(12)),
                item("N.", 8, Some(8)),
                item("N.", 9, None),
                item("N.", 14, None),
            ],
        };
        let mut ambiguous = file.clone();
        ambiguous.occurrences[0].enclosing = Some(range(1, 13));
        let saved = ambiguous.clone();
        scope_local_items(&mut ambiguous);
        assert_eq!(ambiguous, saved);
        scope_local_items(&mut file);
        let items = file.occurrences;
        assert_ne!(items[1].symbol, items[4].symbol);
        assert_eq!(items[1].symbol, items[2].symbol);
        assert_eq!(items[4].symbol, items[5].symbol);
        assert_eq!(items[6].symbol, "rust-analyzer cargo app 1.0.0 N.");
    }
}
