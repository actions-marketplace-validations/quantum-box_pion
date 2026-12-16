//! Bounded human-readable previews of the complete graph and its evidence.
use crate::cli::say;
use crate::quality::{Review, Single};
use crate::review::describe_issue;
use pion::symbols::insights::{Edge, Insights, Site};
use std::collections::BTreeMap;

pub(super) fn print(report: &Review, limit: usize) {
    scope(&report.graph, limit);
    report.quality.similarity.print();
    files(&report.graph, limit);
    functions(&report.graph, limit);
    history(&report.graph, limit);
    candidates(report, limit);
    singles(report, "reachable", &report.quality.single_tests, limit);
    if report.quality.trace.is_some() {
        singles(
            report,
            "observed",
            &report.quality.observed_single_tests,
            limit,
        );
    }
    inputs(report, limit);
    rules(report, limit);
    mutations(report, limit);
    checks(report, limit);
    trace(report, limit);
    design(report, limit);
    timeline(report, limit);
}

fn design(report: &Review, limit: usize) {
    let d = &report.quality.design;
    let t = &d.totals;
    say!(
        "\nDesign: {} production functions, {} files with separate components, {} matching bodies, {} indirect pairs",
        t.functions,
        t.disconnected,
        t.shared_bodies,
        t.implicit_pairs
    );
    say!(
        "  {} data resources, {} unresolved accesses, {} unmatched functions",
        d.resources.len(),
        d.unresolved.len(),
        t.unmatched
    );
    for m in d.modules.iter().take(limit) {
        say!(
            "  {}  cohesion {} ({} components), fan-in {}, fan-out {}, affected {}{}, public {}, foreign fields {}",
            m.path,
            m.cohesion_percent
                .map_or("n/a".to_string(), |n| format!("{n}%")),
            m.components.len(),
            m.incoming,
            m.outgoing,
            m.impact,
            if m.truncated { "+" } else { "" },
            m.exposed,
            m.foreign_fields
        );
    }
    for r in d.resources.iter().filter(|r| r.uses.len() > 1).take(limit) {
        say!("  {} {}  {} accesses", r.kind, r.name, r.uses.len());
        for a in r.uses.iter().take(limit.min(3)) {
            say!(
                "    {:?} {} line {}",
                a.mode,
                report.graph.symbols[a.function].name,
                a.line
            );
        }
    }
    for edge in d.domain_links.iter().take(limit) {
        say!(
            "  Responsibility {} -> {}  {} references, e.g. {} -> {}",
            edge.from,
            edge.to,
            edge.references,
            report.graph.symbols[edge.caller].name,
            report.graph.symbols[edge.callee].name
        );
    }
    for g in d.groups.iter().take(limit) {
        say!(
            "  [{}{}] {}  {} functions, {} unresolved  {}",
            g.origin,
            if g.rejected { ", rejected" } else { "" },
            g.label,
            g.members.len(),
            g.unresolved.len(),
            g.reason
        );
    }
}

fn location(site: &Site) -> String {
    format!("{}:{}", site.path, site.line)
}

fn print_edge(edge: &Edge) {
    say!(
        "    {} -> {}  {}",
        location(&edge.reference),
        location(&edge.definition),
        edge.symbol
    );
}

fn scope(report: &Insights, limit: usize) {
    say!(
        "Indexed files: {}   Non-test functions: {}   Tests: {}   Scenarios: {} (partially or fully unresolved: {})",
        report.files.len(),
        report.functions.len(),
        report.tests,
        report.scenarios,
        report.untraced_scenarios
    );
    say!("Static graph. A missing path does not prove a lack of test coverage.");
    if !report.ambiguous_symbols.is_empty() {
        say!(
            "Skipped symbols with multiple definition sites: {}",
            report.ambiguous_symbols.len()
        );
        for symbol in report.ambiguous_symbols.iter().take(limit) {
            let sites = symbol.sites.iter().map(location).collect::<Vec<_>>();
            say!("  {}  {}", symbol.name, sites.join(", "));
        }
    }
    for diagnostic in report.scenario_diagnostics.iter().take(limit) {
        say!(
            "Unresolved scenario request: {}",
            describe_issue(&diagnostic.issue)
        );
        for path in diagnostic.scenarios.iter().take(limit) {
            say!("  {path}");
        }
    }
    if !report.unrecorded.is_empty() {
        say!(
            "Incomplete compiler records: {}",
            report
                .unrecorded
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
}

fn files(report: &Insights, limit: usize) {
    say!("\nFile dependency cycles (groups: {})", report.cycles.len());
    for group in report.cycles.iter().take(limit) {
        say!(
            "  {} mutually reachable files, example loop",
            group.files.len()
        );
        for edge in &group.example {
            print_edge(edge);
        }
    }
    say!("\nMost referenced files (distinct files)");
    let mut examples = BTreeMap::new();
    for edge in report.files.iter().flat_map(|file| &file.dependencies) {
        examples.entry(&edge.definition.path).or_insert(edge);
    }
    for file in report
        .files
        .iter()
        .take_while(|file| file.incoming > 0)
        .take(limit)
    {
        let changes = file
            .changes
            .map_or_else(String::new, |n| format!(", changes: {n}"));
        say!(
            "  {}  {} in, {} out{}",
            file.path,
            file.incoming,
            file.dependencies.len(),
            changes
        );
        if let Some(edge) = examples.get(&file.path) {
            print_edge(edge);
        }
    }
}

fn functions(report: &Insights, limit: usize) {
    let gaps = report
        .functions
        .iter()
        .filter(|&&id| !report.symbols[id].has_check_path());
    say!(
        "\nNo static path to a known test or supplied scenario (functions: {})",
        gaps.clone().count()
    );
    for &id in gaps.take(limit) {
        let symbol = &report.symbols[id];
        say!(
            "  {}  {}  (direct dependents: {})",
            location(symbol.site.as_ref().unwrap()),
            symbol.name,
            symbol.dependents.len()
        );
    }
    say!("\nNearest checks for referenced functions");
    for &id in report
        .functions
        .iter()
        .filter(|&&id| report.symbols[id].has_check_path())
        .take(limit)
    {
        let symbol = &report.symbols[id];
        say!(
            "  {}  {}  (direct dependents: {})",
            location(symbol.site.as_ref().unwrap()),
            symbol.name,
            symbol.dependents.len()
        );
        for scenario in [false, true] {
            let mut step = symbol;
            let mut path = Vec::new();
            while let Some(next) = if scenario {
                step.next_scenario
            } else {
                step.next_test
            } {
                step = &report.symbols[next];
                path.push(step.name.clone());
            }
            if scenario {
                if let Some(file) = &step.scenario {
                    path.push(file.to_string());
                    say!("    scenario: {}", path.join(" -> "));
                }
            } else if step.test.is_some() {
                say!("    test: {}", path.join(" -> "));
            }
        }
    }
}

fn history(report: &Insights, limit: usize) {
    if let Some(history) = &report.history {
        say!(
            "\nChanged together ({} pairs, {} commits inspected, {} broad commits excluded)",
            history.pairs.len(),
            history.inspected,
            history.excluded
        );
        for pair in history.pairs.iter().take(limit) {
            let relation = if pair.direct_reference {
                "direct reference"
            } else {
                "no direct reference found in indexed items"
            };
            say!(
                "  {} + {}  {} shared ({}%), {}  {}",
                pair.left,
                pair.right,
                pair.shared,
                pair.percent,
                relation,
                pair.examples
                    .iter()
                    .map(|hash| hash.get(..8).unwrap_or(hash))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
    }
}

fn candidates(report: &Review, limit: usize) {
    let q = &report.quality;
    say!("\nRefactoring candidates ({})", q.candidates.len());
    for c in q.candidates.iter().take(limit) {
        let node = &report.graph.symbols[c.function];
        let site = node.site.as_ref().unwrap();
        let reasons = c
            .reasons
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        say!("  {}:{}  {}  {}", site.path, site.line, node.name, reasons);
    }
}

fn singles(report: &Review, kind: &str, tests: &[Single], limit: usize) {
    let num: usize = tests.iter().map(|t| t.functions.len()).sum();
    say!(
        "\nOnly one {kind} Rust test ({} functions, {} tests)",
        num,
        tests.len()
    );
    for entry in tests.iter().take(limit) {
        let node = &report.graph.symbols[entry.test];
        let location = node
            .site
            .as_ref()
            .map(|p| format!("{}:{}", p.path, p.line))
            .unwrap_or_default();
        say!(
            "  {}  {}  {} functions",
            location,
            node.test.as_deref().unwrap_or(&node.name),
            entry.functions.len()
        );
    }
}

fn inputs(report: &Review, limit: usize) {
    let q = &report.quality;
    say!(
        "\nAdditional inputs and binary references ({})",
        q.inputs.len()
    );
    for item in q.inputs.iter().take(limit) {
        let link = item
            .target
            .as_ref()
            .map(|p| format!(" -> {p}"))
            .unwrap_or_default();
        say!(
            "  {}:{}  {}  {}{}",
            item.site.path,
            item.site.line,
            item.kind,
            item.name,
            link
        );
    }
    if !q.missing_sources.is_empty() {
        say!(
            "  Source missing or unparseable for {} indexed files",
            q.missing_sources.len()
        );
    }
}

fn rules(report: &Review, limit: usize) {
    let q = &report.quality;
    if !q.rules.is_empty() {
        let mut rules: Vec<_> = q.rules.iter().collect();
        // Keep failures visible in a bounded preview even for large policies.
        rules.sort_by_key(|r| {
            (
                std::cmp::Reverse(r.violations),
                r.sources > 0 && r.targets > 0,
            )
        });
        let total: usize = rules.iter().map(|r| r.violations).sum();
        say!(
            "\nArchitecture rules ({}, total violations: {total})",
            rules.len()
        );
        for rule in rules.into_iter().take(limit) {
            say!(
                "  {}  {} -> {}  violations: {} (sources: {}, targets: {})",
                rule.rule.id,
                rule.rule.from,
                rule.rule.deny,
                rule.violations,
                rule.sources,
                rule.targets
            );
            if rule.sources == 0 || rule.targets == 0 {
                say!("    No matching sources or targets. Check the rule paths and index.");
            }
            for path in rule.examples.iter().take(limit) {
                for hop in path {
                    say!(
                        "    {}:{} -> {}  {}",
                        hop.reference.path,
                        hop.reference.line,
                        hop.target,
                        hop.symbol
                    );
                }
            }
        }
    }
}

fn mutations(report: &Review, limit: usize) {
    let q = &report.quality;
    if let Some(report) = &q.mutations {
        say!("\nMutations ({})", report.mutations.len());
        for row in report.mutations.iter().take(limit) {
            let m = &row.edit;
            let flag = if row.current {
                ""
            } else {
                " (stale or unindexed)"
            };
            say!(
                "  {}:{}  {} -> {}  {:?}{}",
                m.path,
                m.line,
                m.original,
                m.replacement,
                m.outcome,
                flag
            );
        }
    }
}

fn checks(report: &Review, limit: usize) {
    let q = &report.quality;
    if !q.checks.is_empty() {
        say!("\nVerification jobs ({})", q.checks.len());
        for job in q.checks.iter().take(limit) {
            let evidence = job
                .result
                .as_ref()
                .map(|r| format!("{:?} @ {}", r.outcome, r.revision))
                .unwrap_or_else(|| "no supplied result".into());
            say!(
                "  {}  {}  ({evidence})",
                job.id,
                job.invariant.as_deref().unwrap_or_default()
            );
            for declared in job.inputs.iter().take(limit) {
                let input = &declared.input;
                let status = if declared.available {
                    ""
                } else {
                    " (unavailable or untracked)"
                };
                let named = input.symbol.as_deref().unwrap_or("");
                say!(
                    "    {}  {}{status}  {}  ({} indexed functions)",
                    input.kind,
                    input.path,
                    named,
                    declared.functions.len()
                );
            }
        }
    }
}

fn trace(report: &Review, limit: usize) {
    let q = &report.quality;
    if let Some(trace) = &q.trace {
        let reached = trace.nodes.values().filter(|v| v.hits > 0).count();
        let both = trace
            .links
            .iter()
            .filter(|link| !link.via_command && link.static_reference && link.observed.hits > 0)
            .count();
        let commands = trace.links.iter().filter(|link| link.via_command).count();
        let extra = trace
            .links
            .iter()
            .filter(|link| !link.via_command && !link.static_reference)
            .count();
        say!(
            "\nRuntime sample ({} tests, {} / {} matched probes observed, {} excluded)",
            trace.baseline_tests,
            reached,
            trace.nodes.len(),
            trace.excluded_probes
        );
        say!(
            "  {} links in both, {} nested probes without a direct static link, {} static only, {commands} CLI links",
            both,
            extra,
            trace.links.len() - both - extra - commands
        );
        for file in trace.stale.iter().take(limit) {
            say!("  Skipped changed source: {file}");
        }
        for link in trace
            .links
            .iter()
            .filter(|l| !l.static_reference || l.observed.hits == 0)
            .take(limit)
        {
            let kind = if link.via_command {
                "CLI"
            } else if link.static_reference {
                "static only"
            } else {
                "observed only"
            };
            say!(
                "  {kind}  {} -> {}  {}x",
                report.graph.symbols[link.caller].name,
                report.graph.symbols[link.callee].name,
                link.observed.hits
            );
        }
    }
}

fn design_changes(d: &crate::timeline::Delta, limit: usize) {
    if !d.comparable {
        say!(
            "    Inconclusive design comparison. Check the snapshots, sources and function identities."
        );
    }
    say!(
        "    {} source-backed pairs, {} moved/renamed, unmatched before {} after {}",
        d.profiles_compared,
        d.moved.len(),
        d.unmatched_before,
        d.unmatched_after
    );
    for m in d.moved.iter().take(limit) {
        say!(
            "    {}:{} {} -> {}:{} {}",
            m.from.path,
            m.from.line,
            m.from.name,
            m.to.path,
            m.to.line,
            m.to.name
        );
    }
    for c in d.changes.iter().take(limit) {
        say!(
            "    {:?}  {}  {}  {} -> {}  {}",
            c.direction,
            c.subject,
            c.metric,
            c.before,
            c.after,
            c.action
        );
    }
}

fn timeline(report: &Review, limit: usize) {
    let q = &report.quality;
    if q.timeline.len() > 1 {
        say!("\nDependency history");
        for step in &q.timeline[q.timeline.len().saturating_sub(limit)..] {
            say!(
                "  {}  {} edges, {} cycle groups, {} / {} functions with a Rust test path",
                step.label,
                step.edges,
                step.cycles,
                step.with_test,
                step.functions
            );
            if let Some(d) = &step.delta {
                design_changes(d, limit);
                say!(
                    "    files +{} -{}, edges +{} -{}, groups +{} -{}, test paths +{} -{} ({} functions compared)",
                    d.added_files.len(),
                    d.removed_files.len(),
                    d.added_edges.len(),
                    d.removed_edges.len(),
                    d.added_cycles.len(),
                    d.removed_cycles.len(),
                    d.gained_tests.len(),
                    d.lost_tests.len(),
                    d.compared
                );
                for item in d.lost_tests.iter().take(limit) {
                    say!(
                        "    Lost last Rust test path: {}:{}  {}",
                        item.path,
                        item.line,
                        item.name
                    );
                }
                for (mark, edges) in [("+", &d.added_edges), ("-", &d.removed_edges)] {
                    for [a, b] in edges.iter().take(limit) {
                        say!("    {mark} {a} -> {b}");
                    }
                }
            }
        }
    }
}
