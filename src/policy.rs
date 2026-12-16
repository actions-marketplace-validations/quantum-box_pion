//! File boundaries for the design review. One shortest path per prohibited
//! pair, with the actual source sites a reviewer can inspect.
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use pion::RepoPath;
use pion::symbols::insights::{File, Site};
use serde::{Deserialize, Serialize};

use crate::cli::Failure;
use crate::source::Input;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    pub from: String,
    pub deny: String,
    #[serde(default)]
    pub indirect: bool,
    /// Exceptions only apply to endpoints. Intermediates cannot hide a path.
    #[serde(default)]
    pub except: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Finding {
    #[serde(flatten)]
    pub rule: Rule,
    pub sources: usize,
    pub targets: usize,
    pub violations: usize,
    pub examples: Vec<Vec<Hop>>,
}

#[derive(Debug, Serialize, Clone)]
pub struct Hop {
    pub reference: Site,
    pub target: RepoPath,
    pub line: Option<u32>,
    pub kind: &'static str,
    pub symbol: String,
}

fn matches(prefix: &str, path: &RepoPath) -> bool {
    prefix == "." || path.as_path().starts_with(prefix)
}

const MAX_EXAMPLES: usize = 100;

pub fn check(text: &str, files: &[File], inputs: &[Input]) -> Result<Vec<Finding>, Failure> {
    let policy: Policy = toml::from_str(text)?;
    if policy.rules.is_empty() {
        return Err("policy requires at least one [[rules]] entry".into());
    }
    let mut ids = BTreeSet::new();
    let mut outgoing = BTreeMap::<&RepoPath, Vec<Hop>>::new();
    for file in files {
        outgoing
            .entry(&file.path)
            .or_default()
            .extend(file.dependencies.iter().map(|e| Hop {
                reference: e.reference.clone(),
                target: e.definition.path.clone(),
                line: Some(e.definition.line),
                kind: "symbol",
                symbol: e.symbol.clone(),
            }));
    }
    for input in inputs {
        if let Some(target) = &input.target {
            outgoing.entry(&input.site.path).or_default().push(Hop {
                reference: input.site.clone(),
                target: target.clone(),
                line: None,
                kind: input.kind,
                symbol: input.name.clone(),
            });
        }
    }
    let known: BTreeSet<_> = outgoing
        .keys()
        .copied()
        .chain(outgoing.values().flatten().map(|hop| &hop.target))
        .collect();
    let mut findings = Vec::new();
    for mut rule in policy.rules {
        rule.id = rule.id.trim().to_owned();
        if rule.id.is_empty() || !ids.insert(rule.id.clone()) {
            return Err(format!("empty or duplicate policy ID {:?}", rule.id).into());
        }
        for path in [&rule.from, &rule.deny].into_iter().chain(&rule.except) {
            if path.contains(['*', '?', '\\', '\0'])
                || path.starts_with("./")
                || path.trim().is_empty()
            {
                return Err(format!(
                    "{}: use a workspace-relative file or directory, not {path:?}",
                    rule.id
                )
                .into());
            }
            RepoPath::parse(path)?;
        }
        let allowed = |path: &RepoPath| rule.except.iter().any(|prefix| matches(prefix, path));
        let denied = |path: &RepoPath| matches(&rule.deny, path) && !allowed(path);
        let sources: Vec<_> = outgoing
            .keys()
            .copied()
            .filter(|p| matches(&rule.from, p) && !allowed(p))
            .collect();
        let targets = known.iter().filter(|p| denied(p)).count();
        let mut examples = Vec::new();
        let mut violations = 0;
        for &start in &sources {
            let mut visited = BTreeSet::from([start]);
            let mut queue = VecDeque::from([start]);
            let mut parent = BTreeMap::new();
            while let Some(at) = queue.pop_front() {
                for hop in outgoing.get(at).into_iter().flatten() {
                    let next = &hop.target;
                    if !visited.insert(next) {
                        continue;
                    }
                    parent.insert(next, hop);
                    if rule.indirect {
                        queue.push_back(next);
                    }
                    if !denied(next) {
                        continue;
                    }
                    violations += 1;
                    if examples.len() < MAX_EXAMPLES {
                        let mut path = Vec::new();
                        let mut node = next;
                        while let Some(step) = parent.get(node) {
                            path.push((*step).clone());
                            node = &step.reference.path;
                        }
                        path.reverse();
                        examples.push(path);
                    }
                }
            }
        }
        findings.push(Finding {
            sources: sources.len(),
            targets,
            rule,
            violations,
            examples,
        });
    }
    Ok(findings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pion::symbols::insights::Edge;

    fn site(p: &str) -> Site {
        Site {
            path: RepoPath::parse(p).unwrap(),
            line: 3,
        }
    }
    fn file(name: &str, targets: &[&str]) -> File {
        File {
            path: site(name).path,
            incoming: 0,
            changes: None,
            dependencies: targets
                .iter()
                .map(|p| Edge {
                    reference: site(name),
                    definition: site(p),
                    symbol: "f()".into(),
                })
                .collect(),
        }
    }

    const RULE: &str = "[[rules]]\nid='domain'\nfrom='domain'\ndeny='db'\n";
    #[test]
    fn file_boundaries_follow_cycles_and_report_the_shortest_proof() {
        let files = [
            file("domain/a", &["domain/b", "shared", "long"]),
            file("domain/b", &["domain/a", "db/x"]),
            file("domain2/a", &["db/y"]),
            file("long", &["shared"]),
            file("shared", &["db/x", "db/y"]),
        ];
        let results = check(RULE, &files, &[]).unwrap();
        assert_eq!(results[0].sources, 2);
        assert_eq!(results[0].violations, 1);
        let results = check(
            &format!("{RULE}indirect=true\nexcept=['domain/b','db/y']"),
            &files,
            &[],
        )
        .unwrap();
        let found = &results[0];
        assert_eq!(found.violations, 1);
        assert_eq!(found.targets, 1);
        assert_eq!(found.examples[0].len(), 2);
        assert_eq!(found.examples[0][0].target.as_path(), "domain/b");
    }

    #[test]
    fn catches_file_inputs_without_making_up_a_definition_line() {
        let input = Input {
            site: site("domain/a"),
            kind: "sql",
            name: "db/a.sql".into(),
            target: Some(site("db/a.sql").path),
            owner_line: None,
        };
        let found = check(RULE, &[], &[input]).unwrap();
        assert_eq!(found[0].examples[0][0].line, None);
        assert_eq!(found[0].examples[0][0].kind, "sql");
    }

    #[test]
    fn strict_policies_detect_typos_and_unmatched_scopes() {
        for bad in [
            format!("{RULE}{RULE}"),
            format!("{RULE}indirct=true"),
            RULE.replace("db", "../db"),
            RULE.replace("db", "db/*"),
        ] {
            assert!(check(&bad, &[], &[]).is_err());
        }
        let found = check(RULE, &[], &[]).unwrap();
        assert_eq!((found[0].sources, found[0].targets), (0, 0));
    }
}
