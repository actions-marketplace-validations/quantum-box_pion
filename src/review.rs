use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use pion::checks;
use pion::scenario::ScenarioIssue;
use pion::{
    FallbackCause, PackageName, Reason, RepoPath, ScenarioReason, Selection, SymbolId, TestName,
    TestPlan,
};
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct PlanReview<'a> {
    crates: Vec<CrateReview<'a>>,
    scenarios: Vec<ScenarioReview<'a>>,
    scenario_diagnostics: Vec<ScenarioDiagnosticReview<'a>>,
    checks: Vec<CheckReview<'a>>,
    uncovered: &'a [RepoPath],
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    documentation: &'a BTreeSet<RepoPath>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    scopes: &'a pion::plan::Scopes,
    #[serde(skip_serializing_if = "Option::is_none")]
    trace: Option<&'a pion::plan::TraceCoverage>,
    whole_crates: usize,
    narrowed_tests: usize,
    traced_in_whole_crates: usize,
}

#[derive(Serialize)]
struct CrateReview<'a> {
    package: &'a PackageName,
    all: bool,
    tests: &'a BTreeSet<TestName>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    integration: Vec<&'a str>,
    test_paths: &'a BTreeMap<TestName, Vec<SymbolId>>,
    reasons: Vec<String>,
    features: &'a BTreeSet<String>,
}

#[derive(Serialize)]
struct ScenarioReview<'a> {
    path: &'a RepoPath,
    reasons: Vec<String>,
}

#[derive(Serialize)]
struct ScenarioDiagnosticReview<'a> {
    issue: String,
    scenarios: &'a BTreeSet<RepoPath>,
}

#[derive(Serialize)]
struct CheckReview<'a> {
    id: &'a str,
    selected: bool,
    invariant: Option<&'a str>,
    inputs: &'a [checks::Input],
    reasons: Vec<String>,
}

impl<'a> PlanReview<'a> {
    pub(crate) fn new(plan: &'a TestPlan) -> Self {
        let mut whole_crates = 0;
        let mut narrowed_tests = 0;
        let mut traced_in_whole_crates = 0;
        let crates = plan
            .crates
            .iter()
            .map(|(package, planned)| {
                let all = matches!(planned.selection, Selection::All);
                let tests = match &planned.selection {
                    Selection::All => {
                        whole_crates += 1;
                        traced_in_whole_crates += planned.traced_tests.len();
                        &planned.traced_tests
                    }
                    Selection::Tests(tests) | Selection::Targets { tests, .. } => {
                        narrowed_tests += tests.len();
                        tests
                    }
                };
                let mut reasons: Vec<_> = planned.reasons.iter().collect();
                reasons.sort_by_key(|reason| !matches!(reason, Reason::FellBack { .. }));
                CrateReview {
                    package,
                    all,
                    tests,
                    integration: planned.selection.integration().collect(),
                    test_paths: &planned.test_paths,
                    reasons: reasons.into_iter().map(describe).collect(),
                    features: &planned.features,
                }
            })
            .collect();
        let scenarios = plan
            .scenarios
            .iter()
            .map(|(path, reasons)| ScenarioReview {
                path,
                reasons: reasons.iter().map(describe_scenario).collect(),
            })
            .collect();
        let mut checks: Vec<_> = plan
            .checks
            .iter()
            .map(|(id, decision)| CheckReview {
                id,
                selected: decision.selected,
                invariant: decision.invariant.as_deref(),
                inputs: &decision.inputs,
                reasons: decision.reasons.iter().map(ToString::to_string).collect(),
            })
            .collect();
        checks.sort_by_key(|check| !check.selected);
        Self {
            checks,
            crates,
            scenarios,
            scenario_diagnostics: plan
                .scenario_diagnostics
                .iter()
                .map(|diagnostic| ScenarioDiagnosticReview {
                    issue: describe_issue(&diagnostic.issue),
                    scenarios: &diagnostic.scenarios,
                })
                .collect(),
            uncovered: &plan.uncovered,
            documentation: &plan.documentation,
            scopes: &plan.scopes,
            trace: plan.trace.as_ref(),
            whole_crates,
            narrowed_tests,
            traced_in_whole_crates,
        }
    }

    /// Keep details bounded for GitHub's step summary. The counts always
    /// describe the full plan, and the saved JSON retains every entry.
    fn explain_scope(&self, report: &mut String, limit: usize) {
        let targets: usize = self.crates.iter().map(|c| c.integration.len()).sum();
        if targets > 0 {
            writeln!(
                report,
                "\n{targets} integration test executables selected in full."
            )
            .unwrap();
        }
        if let Some(t) = self.trace {
            writeln!(
                report,
                "\nObserved {} baseline tests. Matched {} probes, excluded {}. Stale files {}.",
                t.baseline_tests,
                t.matched_probes,
                t.excluded_probes,
                t.stale_files.len()
            )
            .unwrap();
        }
        for (path, lines) in self.scopes.iter().take(limit) {
            writeln!(
                report,
                "\nResolved {} changed header line(s) in {}.",
                lines.len(),
                code(path.as_path().as_str())
            )
            .unwrap();
        }
        for doc in self.documentation.iter().take(limit) {
            writeln!(
                report,
                "\nDocumentation outside Rust scope {}",
                code(doc.as_path().as_str())
            )
            .unwrap();
        }
        if self.traced_in_whole_crates != 0 {
            writeln!(
                report,
                "\n{} tests in whole-crate runs also have an individual reference path.",
                self.traced_in_whole_crates,
            )
            .unwrap();
        }
    }

    pub(crate) fn markdown(&self) -> String {
        const CRATE_LIMIT: usize = 40;
        const TEST_LIMIT: usize = 3;
        const SCENARIO_LIMIT: usize = 20;
        const DIAGNOSTIC_LIMIT: usize = 10;
        const FILES_PER_DIAGNOSTIC: usize = 3;
        const FILE_LIMIT: usize = 20;
        const CHECK_LIMIT: usize = 20;
        const REASON_LIMIT: usize = 3;

        let mut report = String::from("### Pion test plan\n\n");
        writeln!(
            report,
            "**{}** selected crates · **{}** whole-crate runs · **{}** individually selected tests · \
             **{}** API scenarios · **{}** uncovered files",
            self.crates.len(),
            self.whole_crates,
            self.narrowed_tests,
            self.scenarios.len(),
            self.uncovered.len(),
        )
        .unwrap();
        self.explain_scope(&mut report, FILE_LIMIT);
        if !self.crates.is_empty() {
            report.push_str("\n#### Selected crates\n\n");
            if self
                .crates
                .iter()
                .take(CRATE_LIMIT)
                .any(|planned| !planned.test_paths.is_empty())
            {
                report.push_str("Reference paths run from the changed definition to the test.\n\n");
            }
            for planned in self.crates.iter().take(CRATE_LIMIT) {
                let label = planned.label();
                writeln!(report, "- {} · {label}", code(planned.package.as_str())).unwrap();
                if !planned.features.is_empty() {
                    let features = planned
                        .features
                        .iter()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ");
                    writeln!(report, "  - Features {}", code(&features)).unwrap();
                }
                for reason in planned.reasons.iter().take(REASON_LIMIT) {
                    writeln!(report, "  - {}", code(reason)).unwrap();
                }
                if planned.reasons.len() > REASON_LIMIT {
                    writeln!(
                        report,
                        "  - {} more reasons in the saved plan",
                        planned.reasons.len() - REASON_LIMIT
                    )
                    .unwrap();
                }
                for test in planned.tests.iter().take(TEST_LIMIT) {
                    write!(report, "  - {}", code(test.as_str())).unwrap();
                    if let Some(path) = planned.test_paths.get(test).filter(|path| !path.is_empty())
                    {
                        write!(report, " · {}", reference_path(path)).unwrap();
                    }
                    report.push('\n');
                }
                if planned.tests.len() > TEST_LIMIT {
                    writeln!(
                        report,
                        "  - {} more named tests in the saved plan",
                        planned.tests.len() - TEST_LIMIT
                    )
                    .unwrap();
                }
            }
            omitted(&mut report, self.crates.len(), CRATE_LIMIT, "crates");
        }
        if !self.scenarios.is_empty() {
            report.push_str("\n#### Selected API scenarios\n\n");
            for scenario in self.scenarios.iter().take(SCENARIO_LIMIT) {
                writeln!(report, "- {}", code(scenario.path.as_path().as_str())).unwrap();
                for reason in scenario.reasons.iter().take(REASON_LIMIT) {
                    writeln!(report, "  - {}", code(reason)).unwrap();
                }
                if scenario.reasons.len() > REASON_LIMIT {
                    writeln!(
                        report,
                        "  - {} more reasons in the saved plan",
                        scenario.reasons.len() - REASON_LIMIT
                    )
                    .unwrap();
                }
            }
            omitted(
                &mut report,
                self.scenarios.len(),
                SCENARIO_LIMIT,
                "API scenarios",
            );
        }
        if !self.scenario_diagnostics.is_empty() {
            report.push_str("\n#### API scenario diagnostics\n\n");
            for diagnostic in self.scenario_diagnostics.iter().take(DIAGNOSTIC_LIMIT) {
                writeln!(
                    report,
                    "- {} · {} scenario files",
                    code(&diagnostic.issue),
                    diagnostic.scenarios.len(),
                )
                .unwrap();
                for path in diagnostic.scenarios.iter().take(FILES_PER_DIAGNOSTIC) {
                    writeln!(report, "  - {}", code(path.as_path().as_str())).unwrap();
                }
                if diagnostic.scenarios.len() > FILES_PER_DIAGNOSTIC {
                    writeln!(
                        report,
                        "  - {} more files in the saved plan",
                        diagnostic.scenarios.len() - FILES_PER_DIAGNOSTIC,
                    )
                    .unwrap();
                }
            }
            omitted(
                &mut report,
                self.scenario_diagnostics.len(),
                DIAGNOSTIC_LIMIT,
                "diagnostic groups",
            );
        }
        if !self.checks.is_empty() {
            let selected = self.checks.iter().filter(|check| check.selected).count();
            writeln!(
                report,
                "\n#### Verification checks · {selected} of {} selected\n",
                self.checks.len()
            )
            .unwrap();
            for check in self.checks.iter().take(CHECK_LIMIT) {
                let status = if check.selected {
                    "selected"
                } else {
                    "unchanged inputs"
                };
                writeln!(report, "- {} · {status}", code(check.id)).unwrap();
                if let Some(invariant) = check.invariant {
                    writeln!(report, "  - {}", code(invariant)).unwrap();
                }
                for reason in check.reasons.iter().take(REASON_LIMIT) {
                    writeln!(report, "  - {}", code(reason)).unwrap();
                }
                if check.reasons.len() > REASON_LIMIT {
                    writeln!(
                        report,
                        "  - {} more reasons in the saved plan",
                        check.reasons.len() - REASON_LIMIT
                    )
                    .unwrap();
                }
            }
            omitted(
                &mut report,
                self.checks.len(),
                CHECK_LIMIT,
                "verification checks",
            );
        }
        if !self.uncovered.is_empty() {
            report.push_str("\n#### Uncovered files\n\n");
            for path in self.uncovered.iter().take(FILE_LIMIT) {
                writeln!(report, "- {}", code(path.as_path().as_str())).unwrap();
            }
            omitted(
                &mut report,
                self.uncovered.len(),
                FILE_LIMIT,
                "uncovered files",
            );
        }
        report
    }
}

pub(super) fn describe_scenario(reason: &ScenarioReason) -> String {
    match reason {
        ScenarioReason::FileChanged => String::from("the scenario changed"),
        ScenarioReason::Reaches { changed, handler } => format!("{handler} reaches {changed}"),
        ScenarioReason::RouteRegistrationChanged { symbol } => {
            format!("route registration changed: {symbol}")
        }
        ScenarioReason::CrateNotNarrowed { package } => {
            format!("{package} runs all tests, so handlers were not traced")
        }
        ScenarioReason::Untraced { package } => {
            format!("a request could not be tied to a handler, and {package} is affected")
        }
    }
}

pub(super) fn describe(reason: &Reason) -> String {
    match reason {
        Reason::FileChanged { path } => format!("changed: {path}"),
        Reason::IntegrationTarget { path, targets } => format!(
            "{path} selects integration targets {}",
            targets.iter().cloned().collect::<Vec<_>>().join(", ")
        ),
        Reason::DependsOnCrate { package } => format!("depends on: {package}"),
        Reason::DependsOnExternal {
            name,
            version,
            features,
        } if features.is_empty() => format!("depends on: {name} {version} (Cargo.lock)"),
        Reason::DependsOnExternal {
            name,
            version,
            features,
        } => format!(
            "depends on: {name} {version} (Cargo.lock), optional: enabled by feature {}",
            features.join(", ")
        ),
        Reason::DependsOnWorkspaceDependency { name } => {
            format!("workspace dependency changed: {name}")
        }
        Reason::Observed {
            through,
            test,
            via_command,
        } => format!(
            "observed {test} reaching {through}{}",
            if *via_command { " via CLI" } else { "" }
        ),
        Reason::Reaches { changed } => format!("reaches: {changed}"),
        Reason::FellBack { cause } => describe_fallback(cause),
    }
}

fn describe_fallback(cause: &FallbackCause) -> String {
    match cause {
        FallbackCause::WorkspaceGlobal { path } => {
            format!("workspace-wide input changed: {path}")
        }
        FallbackCause::NotInIndex { path } => {
            format!("could not match the Git line diff to the index: {path}")
        }
        FallbackCause::OutsideDefinitions { path, line } => {
            format!("changed outside every definition: {path}:{line}")
        }
        FallbackCause::UnnamedTest { test } => format!("a reached test has no name: {test}"),
        FallbackCause::NotRecorded { package } => {
            format!("references were not recorded for: {package}")
        }
        FallbackCause::NoRunnableReferences => {
            "a changed definition reached no runnable test or scenario".to_owned()
        }
    }
}

impl CrateReview<'_> {
    fn label(&self) -> String {
        if self.all {
            String::from("all tests")
        } else if !self.integration.is_empty() {
            format!(
                "{} integration targets and {} named tests",
                self.integration.len(),
                self.tests.len()
            )
        } else {
            format!("{} selected tests", self.tests.len())
        }
    }
}

pub(super) fn describe_issue(issue: &ScenarioIssue) -> String {
    match issue {
        ScenarioIssue::NoHandler { method, path } => format!("no handler for {method} {path}"),
        ScenarioIssue::GraphqlFieldNotFound {
            method,
            path,
            field,
        } => {
            format!("no resolver for field {field} in {method} {path}")
        }
        ScenarioIssue::UnreadableRequest { method, path } => format!(
            "incomplete request ({}, {})",
            method.as_deref().unwrap_or("missing method"),
            path.as_deref().unwrap_or("missing path"),
        ),
        ScenarioIssue::UnreadableFile => String::from("scenario file could not be read"),
        ScenarioIssue::NoRequests => String::from("no requests found"),
        ScenarioIssue::NoReferenceGraph => String::from("no reference graph available"),
    }
}

fn omitted(report: &mut String, count: usize, limit: usize, kind: &str) {
    if count > limit {
        writeln!(report, "- {} more {kind} in the saved plan", count - limit).unwrap();
    }
}

fn reference_path(path: &[SymbolId]) -> String {
    const LIMIT: usize = 8;
    let mut trail: Vec<_> = path
        .iter()
        .take(if path.len() > LIMIT { LIMIT - 2 } else { LIMIT })
        .map(|symbol| code(&symbol.to_string()))
        .collect();
    if path.len() > LIMIT {
        trail.push("…".to_owned());
        trail.push(code(&path[path.len() - 1].to_string()));
    }
    trail.join(" → ")
}

fn code(text: &str) -> String {
    const LIMIT: usize = 160;
    let mut chars = text.chars();
    let mut text: String = chars
        .by_ref()
        .take(LIMIT)
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    if chars.next().is_some() {
        text.push('…');
    }
    let mut current = 0;
    let mut longest = 0;
    for character in text.chars() {
        if character == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    let fence = "`".repeat(longest + 1);
    format!("{fence} {text} {fence}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_plan_reports_exact_counts_and_one_real_path() {
        let plan: TestPlan = serde_json::from_str(
            r#"{
                "crates": {
                    "app": {
                        "selection": {"tests": ["tests::login"]},
                        "reasons": [],
                        "test_paths": {"tests::login": ["api::store", "api::login", "api::tests::login"]}
                    },
                    "server": {
                        "selection": "all",
                        "reasons": [{"reason": "fell_back", "cause": {"cause": "outside_definitions", "path": "src/main.rs", "line": 6}}]
                    }
                },
                "scenarios": {"scenarios/login.yml": [{"reason": "file_changed"}]},
                "scenario_diagnostics": [
                    {"reason": "no_handler", "method": "GET", "path": "/missing",
                     "scenarios": ["scenarios/health.yml"]}
                ],
                "uncovered": ["outside`file"]
            }"#,
        )
        .unwrap();
        let markdown = PlanReview::new(&plan).markdown();
        assert!(markdown.contains(
            "**2** selected crates · **1** whole-crate runs · **1** individually selected tests"
        ));
        assert!(markdown.contains("` api::store ` → ` api::login ` → ` api::tests::login `"));
        assert!(markdown.contains("changed outside every definition: src/main.rs:6"));
        assert!(markdown.contains("scenarios/login.yml"));
        assert!(markdown.contains("no handler for GET /missing"));
        assert!(markdown.contains("scenarios/health.yml"));
        assert!(markdown.contains("`` outside`file ``"));
    }
}
