//! Narrowing from the records `pion-rustc` writes while the fixture
//! workspace compiles.
//!
//! The records in `tests/fixtures/records` are checked in, because writing
//! them needs the nightly toolchain the wrapper is built for. Regenerate
//! them after changing the fixture workspace or the wrapper:
//!
//! ```bash
//! nightly=nightly-2026-06-04
//! cargo +"$nightly" build --locked --manifest-path driver/Cargo.toml
//! scratch="$(mktemp -d)"
//! cd tests/fixtures/workspace
//! RUSTC_WORKSPACE_WRAPPER=$PWD/../../../driver/target/debug/pion-rustc \
//!   PION_REFS_DIR="$scratch/refs" \
//!   cargo +"$nightly" check --all-targets --target-dir "$scratch/target"
//! # The fixture has unique target names. Keep its filenames independent of Cargo hashes.
//! for file in "$scratch"/refs/*.json; do
//!   name="$(basename "$file" | sed -E 's/-[0-9a-f]+[.]/./')"
//!   cp "$file" "../records/$name"
//! done
//! ```

use std::collections::BTreeMap;

use camino::Utf8PathBuf;
use pion::git::ChangedLine;
use pion::scenario::{self, Scenario};
use pion::{
    ChangeSet, Narrowing, Planner, ReferenceGraph, RepoPath, Selection, TestPlan, WorkspaceGraph,
    records,
};

fn fixtures() -> Utf8PathBuf {
    Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .canonicalize_utf8()
        .expect("fixtures exist")
}

struct Fixture {
    graph: WorkspaceGraph,
    symbols: ReferenceGraph,
    scenarios: Vec<Scenario>,
    scenario_roots: Vec<RepoPath>,
}

impl Fixture {
    fn load() -> Self {
        Self::load_without_records_for(&[])
    }

    /// Loads the fixture as if recording had failed for `unrecorded` crates.
    fn load_without_records_for(unrecorded: &[&str]) -> Self {
        let root = fixtures().join("workspace");
        let graph = WorkspaceGraph::load(&root.join("Cargo.toml"), &root).expect("workspace loads");
        let mut records =
            records::read_directory(&fixtures().join("records")).expect("records load");
        records
            .unrecorded
            .extend(unrecorded.iter().map(|name| (*name).to_owned()));
        let symbols = ReferenceGraph::from_records(&records, &graph);
        let (scenarios, scenario_roots) = scenario::discover(
            &[root.join("api/tests/scenarios")],
            &root,
            &graph,
            Some(&symbols),
            |path| std::fs::read_to_string(root.join(path.as_path())).ok(),
        )
        .expect("scenarios load");
        Self {
            graph,
            symbols,
            scenarios,
            scenario_roots,
        }
    }

    /// Plans for a change to the only line of `file` that contains `needle`.
    fn plan_edit(&self, file: &str, needle: &str) -> TestPlan {
        let text =
            std::fs::read_to_string(fixtures().join("workspace").join(file)).expect("fixture file");
        let matches: Vec<usize> = text
            .lines()
            .enumerate()
            .filter(|(_, line)| line.contains(needle))
            .map(|(index, _)| index)
            .collect();
        assert_eq!(
            matches.len(),
            1,
            "`{needle}` should be on one line of {file}"
        );
        let path = RepoPath::parse(file).expect("valid path");
        let changes = ChangeSet::classify([path.clone()], &self.graph);
        let lines = BTreeMap::from([(
            path,
            vec![ChangedLine {
                line: u32::try_from(matches[0]).expect("line number fits"),
                gap_to: None,
                text: Some(needle.to_owned()),
                addition_only: false,
            }],
        )]);
        Planner::new(&self.graph)
            .with_narrowing(Narrowing {
                symbols: &self.symbols,
                lines: &lines,
            })
            .with_scenarios(&self.scenarios, &self.scenario_roots)
            .plan(&changes)
            .expect("plan")
    }
}

#[test]
fn packages_with_the_same_test_target_and_function_keep_independent_paths() {
    let mut fixture = Fixture::load();
    let mut records = records::read_directory(&fixtures().join("records")).unwrap();
    // Both packages have tests/test.rs with the same two test names. Only
    // the "unrelated" test in fx-tools calls tools() in these two targets.
    let mut auth = records
        .crates
        .iter()
        .find(|record| {
            record
                .definitions
                .iter()
                .any(|item| item.id == "test::compares_sizes")
        })
        .unwrap()
        .clone();
    auth.package = "fx-auth".into();
    for item in &mut auth.definitions {
        item.file = Some("auth/tests/test.rs".into());
    }
    auth.mentions.clear();
    auth.affects
        .retain(|(changed, _)| changed != "fx_tools::tools");
    records.crates.push(auth);
    for _ in 0..2 {
        fixture.symbols = ReferenceGraph::from_records(&records, &fixture.graph);
        let common = fixture.plan_edit("tools/src/lib.rs", "self.0 == other.0");
        assert_eq!(
            selected(&common),
            ["fx-auth: compares_sizes", "fx-tools: compares_sizes"]
        );
        let separate = fixture.plan_edit("tools/src/lib.rs", "pub fn tools()");
        assert_eq!(
            selected(&separate),
            ["fx-auth: tests::creates_user", "fx-tools: unrelated"]
        );
        records.crates.reverse();
    }
    // A name collision alone must not select the other package's test.
    records
        .crates
        .last_mut()
        .unwrap()
        .affects
        .retain(|(changed, _)| changed != "fx_tools::{impl#0}::eq");
    fixture.symbols = ReferenceGraph::from_records(&records, &fixture.graph);
    let only_tools = fixture.plan_edit("tools/src/lib.rs", "self.0 == other.0");
    assert_eq!(selected(&only_tools), ["fx-tools: compares_sizes"]);
}

#[test]
fn a_shared_crate_name_preserves_references_from_other_targets() {
    let mut fixture = Fixture::load();
    let mut records = records::read_directory(&fixtures().join("records")).unwrap();
    // Another package has a target named fx_tools. Its local symbols need
    // a namespace, but the external reference in tests/test.rs still uses
    // the original, unqualified path of the library function.
    records.crates.push(records::CrateRecords {
        package: "fx-auth".into(),
        definitions: vec![records::Definition {
            id: "fx_tools::main".into(),
            name: "main".into(),
            callable: true,
            test: None,
            file: None,
            first_line: None,
            last_line: None,
        }],
        mentions: vec![],
        affects: vec![],
    });
    fixture.symbols = ReferenceGraph::from_records(&records, &fixture.graph);
    let plan = fixture.plan_edit("tools/src/lib.rs", "pub fn tools()");
    assert_eq!(
        selected(&plan),
        ["fx-auth: tests::creates_user", "fx-tools: unrelated"]
    );
}

/// The selected tests as `crate: name` lines; `crate: *` for a whole crate.
fn selected(plan: &TestPlan) -> Vec<String> {
    let mut lines = Vec::new();
    for (package, crate_plan) in &plan.crates {
        match &crate_plan.selection {
            Selection::Targets { .. } => panic!("no target roles in this fixture"),
            Selection::All => lines.push(format!("{package}: *")),
            Selection::Tests(tests) => {
                lines.extend(tests.iter().map(|test| format!("{package}: {test}")))
            }
        }
    }
    lines
}

fn scenarios(plan: &TestPlan) -> Vec<&str> {
    plan.scenarios
        .keys()
        .map(|path| path.as_path().file_name().expect("file name"))
        .collect()
}

#[test]
fn a_generated_operator_reaches_the_assertion_in_a_target_named_test() {
    let plan = Fixture::load().plan_edit("tools/src/lib.rs", "self.0 == other.0");
    assert_eq!(selected(&plan), ["fx-tools: compares_sizes"]);
    let path = plan
        .crates
        .values()
        .next()
        .unwrap()
        .test_paths
        .values()
        .next()
        .unwrap();
    assert_eq!(
        path.iter()
            .map(|symbol| symbol.as_str())
            .collect::<Vec<_>>(),
        [
            "fx_tools::equality",
            "fx_tools::{impl#0}::eq",
            "test::compares_sizes#1",
            "test::compares_sizes"
        ]
    );
}

#[test]
fn a_method_body_selects_the_tests_and_scenarios_that_call_it() {
    let plan = Fixture::load().plan_edit("core/src/token.rs", "self.age > LIMIT");

    assert_eq!(
        selected(&plan),
        [
            "fx-auth: tests::rejects_expired_token",
            "fx-core: token::tests::token_roundtrip",
        ]
    );
    assert_eq!(scenarios(&plan), ["sign_in.yaml"]);
    let (_, auth) = plan
        .crates
        .iter()
        .find(|(package, _)| package.as_str() == "fx-auth")
        .expect("auth is selected");
    let path = auth
        .test_paths
        .values()
        .next()
        .expect("the selected test has a reference path");
    assert!(path[0].as_str().ends_with("::is_expired"));
    assert!(path.iter().any(|step| step.as_str().ends_with("::execute")));
    assert!(
        path.last()
            .is_some_and(|step| step.as_str().ends_with("::rejects_expired_token"))
    );
}

#[test]
fn a_trait_impl_reaches_callers_of_the_trait_method() {
    let plan = Fixture::load().plan_edit("auth/src/repo.rs", "Some(id)");

    assert_eq!(selected(&plan), ["fx-auth: tests::rejects_expired_token"]);
    assert_eq!(scenarios(&plan), ["sign_in.yaml"]);
}

#[test]
fn a_default_trait_method_reaches_unit_and_integration_tests() {
    let plan = Fixture::load().plan_edit("auth/src/repo.rs", "id > 0");

    assert_eq!(
        selected(&plan),
        ["fx-auth: sign_up_flow", "fx-auth: tests::creates_user"]
    );
    assert_eq!(scenarios(&plan), ["sign_up.yaml"]);
}

#[test]
fn a_struct_field_reaches_everything_that_uses_the_struct() {
    let plan = Fixture::load().plan_edit("core/src/token.rs", "pub age: u32");

    assert_eq!(
        selected(&plan),
        [
            "fx-auth: tests::rejects_expired_token",
            "fx-core: token::tests::token_roundtrip",
        ]
    );
}

#[test]
fn a_handler_selects_only_the_scenarios_that_request_it() {
    let plan = Fixture::load().plan_edit("api/src/lib.rs", "true");

    assert!(plan.crates.is_empty());
    assert_eq!(scenarios(&plan), ["sign_up.yaml"]);
}

#[test]
fn a_call_made_by_derived_code_is_followed() {
    // `Config` derives `Default`. The derived impl, which no source file
    // contains, calls `Limit::default`; the test only calls
    // `Config::default`.
    let plan = Fixture::load().plan_edit("core/src/config.rs", "Limit(3)");

    assert_eq!(
        selected(&plan),
        ["fx-core: config::tests::default_config_has_a_limit"]
    );
}

#[test]
fn an_impl_called_from_inside_a_standard_library_function_is_followed() {
    // The test calls `"x".parse::<Limit>()`. `str::parse` runs
    // `<Limit as FromStr>::from_str` in a body that is not recorded; its
    // `F: FromStr` bound, with `F = Limit`, names the impl.
    let plan = Fixture::load().plan_edit("core/src/config.rs", "format!(\"not a limit: {text}\")");

    assert_eq!(
        selected(&plan),
        ["fx-core: config::tests::a_limit_is_parsed_from_text"]
    );
}

#[test]
fn a_call_to_a_method_the_standard_library_overrides_is_recorded() {
    // `text.bytes().all(..)` runs `<Bytes<'_> as Iterator>::all`. Its
    // arguments differ in shape from those of `Iterator::all`; following its
    // bounds with the trait method's arguments crashed the recording.
    let plan = Fixture::load().plan_edit("core/src/config.rs", "byte.is_ascii_digit()");

    assert_eq!(
        selected(&plan),
        ["fx-core: config::tests::digits_are_recognised"]
    );
}

#[test]
fn a_line_outside_every_definition_falls_back_to_the_crate() {
    let plan = Fixture::load().plan_edit("core/src/token.rs", "use crate::LIMIT;");

    assert_eq!(selected(&plan), ["fx-api: *", "fx-auth: *", "fx-core: *"]);
}

#[test]
fn a_crate_that_could_not_be_recorded_runs_all_its_tests() {
    // Its records may be missing or stale, so which of its tests reach the
    // change is unknown.
    let fixture = Fixture::load_without_records_for(&["fx-auth"]);
    let plan = fixture.plan_edit("core/src/token.rs", "self.age > LIMIT");

    assert_eq!(
        selected(&plan),
        ["fx-auth: *", "fx-core: token::tests::token_roundtrip"]
    );
}

#[test]
fn an_unrecorded_crate_the_change_cannot_reach_is_left_alone() {
    let fixture = Fixture::load_without_records_for(&["fx-tools"]);
    let plan = fixture.plan_edit("core/src/token.rs", "self.age > LIMIT");

    assert_eq!(
        selected(&plan),
        [
            "fx-auth: tests::rejects_expired_token",
            "fx-core: token::tests::token_roundtrip",
        ]
    );
}

#[test]
fn a_derive_line_belongs_to_the_impl_it_generates() {
    // The derived impl has no text of its own; the `#[derive(Default)]`
    // that generates it stands in for it.
    let plan = Fixture::load().plan_edit("core/src/config.rs", "#[derive(Default)]");

    assert_eq!(
        selected(&plan),
        ["fx-core: config::tests::default_config_has_a_limit"]
    );
}
