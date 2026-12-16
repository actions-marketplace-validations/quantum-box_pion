//! Responsibility hypotheses and explicit, versionable human decisions.
//! No relationship in this module is an input to the test selector.
use camino::Utf8Path;
use pion::RepoPath;
use pion::symbols::insights::Insights;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use super::profile::Profile;
use crate::cli::Failure;

#[derive(Debug, Serialize)]
pub struct Group {
    pub id: String,
    pub label: String,
    pub reason: String,
    pub origin: &'static str,
    pub members: Vec<usize>,
    pub unresolved: Vec<String>,
    pub rejected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Suggestions {
    pub revision: String,
    pub groups: Vec<Proposal>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub id: String,
    pub label: String,
    pub reason: String,
    pub members: BTreeSet<usize>,
}

fn validate(id: &str, label: &str, reason: &str) -> Result<(), Failure> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_alphanumeric() || "-_:.".contains(c))
        || label.trim().is_empty()
        || reason.trim().is_empty()
    {
        return Err(
            format!("invalid responsibility {id:?}: supply an ID, a label and a reason").into(),
        );
    }
    Ok(())
}

impl Suggestions {
    pub fn check(&self, revision: &str, valid: impl Fn(usize) -> bool) -> Result<(), Failure> {
        if self.revision != revision {
            return Err(
                "suggestions describe a different graph; regenerate them for this revision".into(),
            );
        }
        let mut ids = BTreeSet::new();
        for p in &self.groups {
            validate(&p.id, &p.label, &p.reason)?;
            if !ids.insert(&p.id) || p.members.is_empty() || !p.members.iter().copied().all(&valid)
            {
                return Err(
                    format!("duplicate or unresolved model responsibility {}", p.id).into(),
                );
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decisions {
    groups: Vec<Decision>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    id: String,
    label: String,
    reason: String,
    #[serde(default)]
    reject: bool,
    #[serde(default)]
    members: Vec<Member>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Member {
    path: String,
    symbol: Option<String>,
}

fn identifiers(name: &str) -> impl Iterator<Item = &str> {
    name.rsplit("::")
        .next()
        .unwrap_or("")
        .trim_end_matches("()")
        .split('_')
        .filter(|token| {
            token.len() >= 4
                && token.chars().all(char::is_alphabetic)
                && !matches!(
                    *token,
                    "from"
                        | "into"
                        | "with"
                        | "test"
                        | "make"
                        | "should"
                        | "value"
                        | "check"
                        | "read"
                        | "write"
                        | "parse"
                        | "load"
                        | "build"
                        | "calculate"
                        | "default"
                        | "impl"
                        | "self"
                        | "data"
                        | "file"
                        | "string"
                        | "name"
                        | "find"
                        | "list"
                        | "format"
                        | "print"
                )
        })
}

type Groups = BTreeMap<String, Group>;

fn candidate(
    groups: &mut Groups,
    id: String,
    label: String,
    reason: String,
    origin: &'static str,
    members: Vec<usize>,
) {
    groups.insert(
        id.clone(),
        Group {
            id,
            label,
            reason,
            origin,
            members,
            unresolved: vec![],
            rejected: false,
            decision: None,
        },
    );
}

fn matching(graph: &Insights, profiles: &BTreeMap<usize, Profile>) -> Groups {
    let mut by_body = BTreeMap::<_, Vec<_>>::new();
    let mut by_word = BTreeMap::<_, BTreeSet<_>>::new();
    for (&id, p) in profiles {
        if p.size >= 40 {
            by_body.entry(&p.body).or_default().push(id);
        }
        for word in identifiers(&graph.symbols[id].name) {
            by_word.entry(word).or_default().insert(id);
        }
    }
    let mut groups = Groups::new();
    for (body, members) in by_body.into_iter().filter(|(_, ids)| ids.len() > 1) {
        candidate(
            &mut groups,
            format!("body:{body}"),
            "Matching bodies".into(),
            "Identical Rust body tokens. Check whether these functions implement the same rule."
                .into(),
            "body",
            members,
        );
    }
    for (word, ids) in by_word
        .into_iter()
        .filter(|(_, ids)| (2..=24).contains(&ids.len()))
    {
        candidate(
            &mut groups,
            format!("word:{word}"),
            word.into(),
            format!("Function names share the token {word}."),
            "name",
            ids.into_iter().collect(),
        );
    }
    groups
}

fn shared(groups: &mut Groups, resources: &[super::data::Resource]) {
    use crate::source::facts::Mode;
    use sha2::{Digest, Sha256};
    for resource in resources {
        let mut writers = BTreeSet::new();
        let mut readers = BTreeSet::new();
        for a in &resource.uses {
            if matches!(a.mode, Mode::Write | Mode::Update) {
                writers.insert(a.function);
            }
            if matches!(a.mode, Mode::Read | Mode::Update) {
                readers.insert(a.function);
            }
        }
        if writers.is_empty() || readers.is_empty() {
            continue;
        }
        let members: Vec<_> = writers.union(&readers).copied().collect();
        if !(2..=24).contains(&members.len()) {
            continue;
        }
        let hash = Sha256::digest(format!("{}:{}", resource.kind, resource.name));
        candidate(groups,format!("data:{hash:x}"),resource.name.clone(),
            "These functions write and read the same resolved resource. Check its ownership and invariants.".into(),"data",members);
    }
}

fn proposals(
    groups: &mut Groups,
    path: &Utf8Path,
    revision: &str,
    profiles: &BTreeMap<usize, Profile>,
) -> Result<(), Failure> {
    let draft: Suggestions =
        serde_json::from_slice(&fs::read(path)?).map_err(|e| format!("{path}: {e}"))?;
    draft.check(revision, |id| profiles.contains_key(&id))?;
    for p in draft.groups {
        candidate(
            groups,
            format!("model:{}", p.id),
            p.label,
            p.reason,
            "model",
            p.members.into_iter().collect(),
        );
    }
    Ok(())
}

impl Member {
    fn matches(
        &self,
        graph: &Insights,
        profiles: &BTreeMap<usize, Profile>,
    ) -> Result<Vec<usize>, Failure> {
        let prefix = RepoPath::parse(&self.path)?;
        Ok(profiles
            .keys()
            .copied()
            .filter(|&id| {
                let s = &graph.symbols[id];
                let file = &s.site.as_ref().unwrap().path;
                (self.path == "." || file.as_path().starts_with(prefix.as_path()))
                    && self.symbol.as_ref().is_none_or(|name| s.name == *name)
            })
            .collect())
    }
}

impl Decision {
    pub fn same_scope(&self, other: &Self) -> bool {
        !self.reject
            && !other.reject
            && self.members.iter().collect::<BTreeSet<_>>() == other.members.iter().collect()
    }

    fn resolve(
        self,
        graph: &Insights,
        profiles: &BTreeMap<usize, Profile>,
    ) -> Result<Group, Failure> {
        let mut members = BTreeSet::new();
        let mut unresolved = vec![];
        for member in &self.members {
            let matches = member.matches(graph, profiles)?;
            if matches.is_empty() || member.symbol.is_some() && matches.len() != 1 {
                unresolved.push(
                    format!(
                        "{} {}",
                        member.path,
                        member.symbol.as_deref().unwrap_or_default()
                    )
                    .trim()
                    .to_owned(),
                );
            } else {
                members.extend(matches);
            }
        }
        Ok(Group {
            id: self.id.clone(),
            label: self.label.clone(),
            reason: self.reason.clone(),
            origin: "reviewed",
            decision: Some(self.clone()),
            members: members.into_iter().collect(),
            unresolved,
            rejected: self.reject,
        })
    }
}

fn decisions(
    groups: &mut Groups,
    path: &Utf8Path,
    graph: &Insights,
    profiles: &BTreeMap<usize, Profile>,
) -> Result<(), Failure> {
    let decisions: Decisions =
        toml::from_str(&fs::read_to_string(path)?).map_err(|e| format!("{path}: {e}"))?;
    let mut ids = BTreeSet::new();
    for d in decisions.groups {
        validate(&d.id, &d.label, &d.reason)?;
        if !ids.insert(d.id.clone()) || d.reject != d.members.is_empty() {
            return Err(format!("{}: unique IDs required. Supply members for decisions and omit members for rejections",d.id).into());
        }
        groups.insert(d.id.clone(), d.resolve(graph, profiles)?);
    }
    Ok(())
}

pub fn groups(
    graph: &Insights,
    profiles: &BTreeMap<usize, Profile>,
    resources: &[super::data::Resource],
    revision: &str,
    suggestions: Option<&Utf8Path>,
    review: Option<&Utf8Path>,
) -> Result<Vec<Group>, Failure> {
    let mut groups = matching(graph, profiles);
    shared(&mut groups, resources);
    if let Some(path) = suggestions {
        proposals(&mut groups, path, revision, profiles)?;
    }
    if let Some(path) = review {
        decisions(&mut groups, path, graph, profiles)?;
    }
    let mut grouped: Vec<_> = groups.into_values().collect();
    grouped.sort_by_key(|g| match g.origin {
        "reviewed" => 0,
        "model" => 1,
        "data" => 2,
        "body" => 3,
        _ => 4,
    });
    Ok(grouped)
}
