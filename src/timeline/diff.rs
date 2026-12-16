//! The same thresholds are used by the CLI, saved reports and CI. An
//! architectural judgement is not inferred from fan-in or cohesion alone.
pub(super) type Key = (pion::RepoPath, String);
use crate::design::{Design, DomainLink, Guarantees, Module, Profile, Totals, roles::Decision};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
struct Role {
    id: String,
    decision: Option<Decision>,
    unresolved: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct Baseline {
    pub profiles: BTreeMap<usize, Profile>,
    pub modules: Vec<Module>,
    pub totals: Totals,
    pub policies: BTreeMap<String, usize>,
    pub invariants: BTreeMap<String, String>,
    #[serde(default)]
    pub guarantees: Guarantees,
    #[serde(default)]
    groups: Vec<Role>,
    #[serde(default)]
    domain_links: Vec<DomainLink>,
}

impl From<&Design> for Baseline {
    fn from(d: &Design) -> Self {
        Self {
            profiles: d.profiles.clone(),
            modules: d.modules.clone(),
            totals: d.totals.clone(),
            policies: d.policies.clone(),
            invariants: d.invariants.clone(),
            guarantees: d.guarantees.clone(),
            groups: d
                .groups
                .iter()
                .filter(|g| g.decision.is_some())
                .map(|g| Role {
                    id: g.id.clone(),
                    decision: g.decision.clone(),
                    unresolved: g.unresolved.clone(),
                })
                .collect(),
            domain_links: d.domain_links.clone(),
        }
    }
}

impl Baseline {
    fn assignments(&self) -> BTreeMap<&str, &Decision> {
        self.groups
            .iter()
            .filter(|g| g.unresolved.is_empty())
            .filter_map(|g| Some((g.id.as_str(), g.decision.as_ref()?)))
            .collect()
    }

    fn links(&self) -> BTreeMap<(&str, &str), usize> {
        self.domain_links
            .iter()
            .map(|e| ((e.from.as_str(), e.to.as_str()), e.references))
            .collect()
    }

    pub fn validate(&self, ids: &[usize]) -> Result<(), &'static str> {
        let known: BTreeSet<_> = ids.iter().copied().collect();
        if self.profiles.keys().any(|id| !known.contains(id)) {
            return Err("invalid profile reference in snapshot");
        }
        if self.modules.iter().any(|m| {
            m.components
                .iter()
                .flatten()
                .any(|id| !self.profiles.contains_key(id))
        }) {
            return Err("invalid component reference in snapshot");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Regression,
    Review,
    Improvement,
}
use Direction::*;

#[derive(Debug, Serialize)]
pub struct Change {
    pub direction: Direction,
    pub metric: &'static str,
    pub subject: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<pion::symbols::insights::Site>,
    pub before: usize,
    pub after: usize,
    pub action: &'static str,
}

impl Change {
    pub fn blocks(&self) -> bool {
        self.direction == Regression
    }
}

fn measure(
    changes: &mut Vec<Change>,
    name: &str,
    metric: &'static str,
    before: usize,
    after: usize,
    if_increased: Direction,
    action: &'static str,
) {
    if before == after {
        return;
    }
    let direction = match if_increased {
        Regression if after < before => Improvement,
        Improvement if after < before => Regression,
        _ => if_increased,
    };
    changes.push(Change {
        subject: name.to_owned(),
        site: None,
        metric,
        before,
        after,
        direction,
        action,
    });
}

pub(super) fn added(changes: &mut Vec<Change>, key: &Key, line: u32, p: &Profile) {
    if p.complexity >= 10 {
        changes.push(Change {
            direction: Regression,
            metric: "new_complexity",
            subject: format!("{}:{line}  {}", key.0, key.1),
            site: Some(pion::symbols::insights::Site {
                path: key.0.clone(),
                line,
            }),
            before: 0,
            after: p.complexity,
            action: "Check whether the new or unmatched function combines independent decisions.",
        });
    }
}

pub(super) fn function(changes: &mut Vec<Change>, key: &Key, line: u32, a: &Profile, b: &Profile) {
    let start = changes.len();
    let name = format!("{}:{line}  {}", key.0, key.1);
    if a.complexity.max(b.complexity) >= 10 {
        measure(
            changes,
            &name,
            "complexity",
            a.complexity,
            b.complexity,
            Regression,
            "Review nested branches and split independent decisions.",
        );
    }
    measure(
        changes,
        &name,
        "static_witnesses",
        a.tests,
        b.tests,
        if a.tests.min(b.tests) == 0 {
            Improvement
        } else {
            Review
        },
        "Inspect the static test paths. The count is capped at two.",
    );
    measure(
        changes,
        &name,
        "direct_dependents",
        a.dependents,
        b.dependents,
        Review,
        "Check whether callers now depend on an implementation detail.",
    );
    if a.visibility != b.visibility {
        let public =
            |p: &Profile| usize::from(p.visibility == crate::source::facts::Visibility::Public);
        measure(
            changes,
            &name,
            "public_api",
            public(a),
            public(b),
            Review,
            "Check the required visibility of this function.",
        );
    }
    if let (Some(old), Some(now)) = (a.observed, b.observed) {
        measure(
            changes,
            &name,
            "observed_tests",
            old,
            now,
            Review,
            "Compare only samples run with the same test inventory.",
        );
    }
    for change in &mut changes[start..] {
        change.site = Some(pion::symbols::insights::Site {
            path: key.0.clone(),
            line,
        });
    }
}

fn duplicates(base: &Baseline) -> BTreeMap<&str, usize> {
    let mut result = BTreeMap::new();
    for p in base.profiles.values().filter(|p| p.size >= 40) {
        *result.entry(p.body.as_str()).or_default() += 1;
    }
    result
}

pub(super) fn workspace(changes: &mut Vec<Change>, a: &Baseline, b: &Baseline) {
    domain_references(changes, a, b);
    modules(changes, a, b);
    repeated_bodies(changes, a, b);
    policies(changes, a, b);
    boundaries(changes, &a.guarantees, &b.guarantees);
    verification(changes, &a.guarantees, &b.guarantees);
}

/// Compare only stable, fully resolved reviewer decisions. Reassigning
/// selectors must not look like a code-level change in coupling.
fn domain_references(changes: &mut Vec<Change>, a: &Baseline, b: &Baseline) {
    let current = b.assignments();
    let stable: BTreeSet<_> = a
        .assignments()
        .into_iter()
        .filter_map(|(id, old)| old.same_scope(current.get(id)?).then_some(id))
        .collect();
    let left = a.links();
    let right = b.links();
    for &(from, to) in left.keys().chain(right.keys()).collect::<BTreeSet<_>>() {
        if stable.contains(from) && stable.contains(to) {
            measure(
                changes,
                &format!("{from} → {to}"),
                "domain_references",
                left.get(&(from, to)).copied().unwrap_or_default(),
                right.get(&(from, to)).copied().unwrap_or_default(),
                Review,
                "Trace the reference between these confirmed responsibilities.",
            );
        }
    }
}

fn modules(changes: &mut Vec<Change>, a: &Baseline, b: &Baseline) {
    let index: BTreeMap<_, _> = a.modules.iter().map(|m| (&m.path, m)).collect();
    for y in &b.modules {
        let path = &y.path;
        if let Some(x) = index.get(path) {
            for (metric, before, after, action) in [
                (
                    "fan_out",
                    x.outgoing,
                    y.outgoing,
                    "Inspect new imports and responsibility boundaries.",
                ),
                (
                    "fan_in",
                    x.incoming,
                    y.incoming,
                    "Look for a stable shared interface.",
                ),
                (
                    "public_functions",
                    x.exposed,
                    y.exposed,
                    "Review whether this visibility is intentional.",
                ),
                (
                    "foreign_fields",
                    x.foreign_fields,
                    y.foreign_fields,
                    "Check access to fields declared in other files.",
                ),
                (
                    "components",
                    x.components.len(),
                    y.components.len(),
                    "Check independent clusters against responsibilities.",
                ),
                (
                    "responsibilities",
                    x.roles.len(),
                    y.roles.len(),
                    "Inspect the reviewed domain assignments.",
                ),
            ] {
                measure(changes, path, metric, before, after, Review, action);
            }
            if !x.truncated && !y.truncated {
                measure(
                    changes,
                    path,
                    "affected_files",
                    x.impact,
                    y.impact,
                    Review,
                    "Trace which reference introduced the new impact path.",
                );
            }
            if let (Some(old), Some(now)) = (
                x.structural_similarity_percent,
                y.structural_similarity_percent,
            ) && x.structural_fingerprint != y.structural_fingerprint
            {
                measure(
                    changes,
                    path,
                    "structural_similarity_percent",
                    old,
                    now,
                    Review,
                    "Compare shared callers and references. Corpus size and vector coverage can also shift the mean.",
                );
            }
            if let (Some(old), Some(now)) = (x.cohesion_percent, y.cohesion_percent) {
                measure(
                    changes,
                    path,
                    "cohesion_percent",
                    old,
                    now,
                    Review,
                    "Inspect connected components and shared fields.",
                );
            }
        }
    }
}

fn repeated_bodies(changes: &mut Vec<Change>, a: &Baseline, b: &Baseline) {
    let left = duplicates(a);
    let right = duplicates(b);
    for hash in left.keys().chain(right.keys()).collect::<BTreeSet<_>>() {
        let before = left.get(hash).copied().unwrap_or_default();
        let after = right.get(hash).copied().unwrap_or_default();
        if before.max(after) > 1 {
            measure(
                changes,
                &format!("body:{hash}"),
                "matching_bodies",
                before,
                after,
                Review,
                "Confirm that these copies implement the same rule before merging.",
            );
        }
    }
}

fn policies(changes: &mut Vec<Change>, a: &Baseline, b: &Baseline) {
    for (key, &now) in &b.policies {
        measure(
            changes,
            key,
            "policy_violations",
            a.policies.get(key).copied().unwrap_or_default(),
            now,
            Regression,
            "Inspect the forbidden path on the rules tab.",
        );
    }
    for id in a.policies.keys().filter(|k| !b.policies.contains_key(*k)) {
        measure(
            changes,
            id,
            "policy_present",
            1,
            0,
            Improvement,
            "Restore the rule or explicitly update the baseline.",
        );
    }
    for (id, rule) in &a.invariants {
        if b.invariants.get(id) != Some(rule) {
            measure(
                changes,
                id,
                "invariant_unchanged",
                1,
                0,
                Improvement,
                "Check the previous invariant before accepting a change.",
            );
        }
    }
}

fn boundaries(changes: &mut Vec<Change>, before: &Guarantees, after: &Guarantees) {
    for (id, rule) in &before.boundaries {
        if let Some(other) = after.boundaries.get(id) {
            measure(
                changes,
                id,
                "boundary_unchanged",
                1,
                usize::from(rule == other),
                Improvement,
                "Compare the protected endpoints, indirect paths and exceptions before updating the baseline.",
            );
            if rule == other && before.active.contains(id) && !after.active.contains(id) {
                measure(
                    changes,
                    id,
                    "boundary_matched",
                    1,
                    0,
                    Improvement,
                    "The rule no longer matches both endpoints. Check for moved files or incomplete reference data.",
                );
            }
        }
    }
}

// Selection is intentionally path based. A declared one-to-one build-file
// move is evidence for the review only, and still appears in the timeline.
fn moved_input<'a>(
    id: &str,
    old: &pion::checks::Input,
    before: &Guarantees,
    after: &'a Guarantees,
) -> Option<&'a pion::RepoPath> {
    if old.kind != pion::checks::InputKind::Build
        || !before.build_files.get(id)?.paths.contains(&old.path)
    {
        return None;
    }
    // Only moves to resolved build files of this job survive collection.
    let path = after.build_files.get(id)?.moves.get(&old.path)?;
    let new = pion::checks::Input {
        path: path.clone(),
        ..old.clone()
    };
    (!before.inputs.get(id)?.contains(&new)).then_some(path)
}

fn verification(changes: &mut Vec<Change>, before: &Guarantees, after: &Guarantees) {
    for (id, inputs) in &before.inputs {
        let Some(current) = after.inputs.get(id) else {
            continue;
        };
        for input in inputs {
            let subject = format!(
                "{id} · {} {} {}",
                input.kind,
                input.path,
                input.symbol.as_deref().unwrap_or("")
            )
            .trim_end()
            .to_owned();
            if !current.contains(input) {
                if let Some(to) = moved_input(id, input, before, after) {
                    measure(
                        changes,
                        &format!("{subject} → {to}"),
                        "verification_input_moved",
                        0,
                        1,
                        Review,
                        "Check that the renamed build input is exercised by the same job.",
                    );
                    continue;
                }
                measure(
                    changes,
                    &subject,
                    "verification_input",
                    1,
                    0,
                    Improvement,
                    "Restore the removed input or review and update its declaration.",
                );
            } else if before.resolved.get(id).is_some_and(|s| s.contains(input))
                && !after.resolved.get(id).is_some_and(|s| s.contains(input))
            {
                measure(
                    changes,
                    &subject,
                    "verification_input_resolved",
                    1,
                    0,
                    Improvement,
                    "Check whether the referenced path or unique symbol moved or disappeared.",
                );
            }
        }
    }
}
