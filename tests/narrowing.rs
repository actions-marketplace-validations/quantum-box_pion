//! Narrowing inside crates and scenario selection, against a real
//! rust-analyzer index of `tests/fixtures/workspace`.
//!
//! ```text
//! scenarios/sign_in.yaml -> sign_in_handler -> SignIn::execute -> Token::is_expired
//!                                                    `-> dyn UserRepository::find
//! scenarios/sign_up.yaml -> sign_up_handler -> sign_up -> dyn UserRepository::insert
//!                        `-> health_handler
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use camino::{Utf8Path, Utf8PathBuf};
use pion::git::ChangedLine;
use pion::lockfile::{LockChange, LockedPackage};
use pion::scenario::{self, Scenario};
use pion::scip::Index;
use pion::symbols::SelectionLevel;
use pion::{
    ChangeSet, FallbackCause, Narrowing, Planner, Reason, ReferenceGraph, RepoPath, ScenarioReason,
    Selection, TestPlan, WorkspaceGraph,
};

fn root() -> Utf8PathBuf {
    Utf8PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/workspace")
        .canonicalize_utf8()
        .expect("fixture workspace exists")
}

/// The fixture's index, built once per test run.
fn index_file() -> &'static Path {
    static FILE: OnceLock<PathBuf> = OnceLock::new();
    FILE.get_or_init(|| {
        // nextest starts a separate process for each test. Shadow CI can
        // provide a read-only index of this checkout's fixture to all of them.
        if let Some(index) = std::env::var_os("PION_NARROWING_FIXTURE_INDEX") {
            return PathBuf::from(index)
                .canonicalize()
                .expect("fixture index is readable");
        }
        let output = Utf8Path::new(env!("CARGO_TARGET_TMPDIR")).join("fixture.scip");
        let status = Command::new("rust-analyzer")
            .arg("scip")
            .arg(root())
            .arg("--output")
            .arg(&output)
            .status()
            .expect("rust-analyzer is installed (rustup component add rust-analyzer)");
        assert!(status.success(), "rust-analyzer scip failed");
        output.into_std_path_buf()
    })
}

fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| {
        Index::decode(&std::fs::read(index_file()).expect("index was written"))
            .expect("valid index")
    })
}

struct Fixture {
    graph: WorkspaceGraph,
    symbols: ReferenceGraph,
    scenarios: Vec<Scenario>,
    scenario_roots: Vec<RepoPath>,
}

impl Fixture {
    fn load() -> Self {
        let root = root();
        let graph = WorkspaceGraph::load(&root.join("Cargo.toml"), &root).expect("workspace loads");
        let symbols =
            ReferenceGraph::build_with_source(index(), &graph, SelectionLevel::All, |path| {
                std::fs::read_to_string(root.join(path.as_path())).ok()
            });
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

    /// Plans for a change to the lines of `file` that contain `needle`.
    fn plan_edit(&self, file: &str, needle: &str) -> TestPlan {
        self.plan_lines(file, vec![edit(file, needle)])
    }

    fn plan_lines(&self, file: &str, lines: Vec<ChangedLine>) -> TestPlan {
        self.plan_changes(BTreeMap::from([(path(file), lines)]))
    }

    fn plan_changes(&self, lines: BTreeMap<RepoPath, Vec<ChangedLine>>) -> TestPlan {
        self.plan_with_roles(lines, &Default::default())
    }

    fn plan_with_roles(
        &self,
        lines: BTreeMap<RepoPath, Vec<ChangedLine>>,
        roles: &pion::plan::InputRoles,
    ) -> TestPlan {
        let changes = ChangeSet::classify(lines.keys().cloned(), &self.graph);
        Planner::new(&self.graph)
            .with_input_roles(roles)
            .with_narrowing(Narrowing {
                symbols: &self.symbols,
                lines: &lines,
            })
            .with_scenarios(&self.scenarios, &self.scenario_roots)
            .plan(&changes)
            .expect("plan")
    }
}

fn path(raw: &str) -> RepoPath {
    RepoPath::parse(raw).expect("valid path")
}

/// The zero-based number of the only line of `file` that contains `needle`.
fn line_of(file: &str, needle: &str) -> u32 {
    let text = std::fs::read_to_string(root().join(file)).expect("fixture file");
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
    u32::try_from(matches[0]).expect("line number fits")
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
fn a_macro_in_an_impl_reaches_users_of_the_indexed_receiver() {
    let mut fixture = Fixture::load();
    let file = "tools/src/lib.rs";
    let plan = fixture.plan_edit(file, "self.0 == other.0");
    assert_eq!(selected(&plan), ["fx-tools: compares_sizes"]);

    // With no source, the index alone has no edge out of the macro.
    fixture.symbols = ReferenceGraph::build(index(), &fixture.graph);
    let plan = fixture.plan_edit(file, "self.0 == other.0");
    assert_eq!(selected(&plan), ["fx-auth: *", "fx-tools: *"]);
}

#[test]
fn a_method_body_selects_the_tests_and_scenarios_that_call_it() {
    let fixture = Fixture::load();
    let plan = fixture.plan_edit("core/src/token.rs", "self.age > LIMIT");

    assert_eq!(
        selected(&plan),
        [
            "fx-auth: tests::rejects_expired_token",
            "fx-core: token::tests::token_roundtrip",
        ]
    );
    assert_eq!(scenarios(&plan), ["sign_in.yaml"]);
}

#[test]
fn insights_trace_checks_for_unchanged_code_across_crates_and_trait_dispatch() {
    let fixture = Fixture::load();
    let report = fixture.symbols.insights(&fixture.scenarios);
    let function = |suffix: &str| {
        let mut matches = report
            .functions
            .iter()
            .map(|&index| &report.symbols[index])
            .filter(|symbol| symbol.name.ends_with(suffix));
        let item = matches.next().expect("indexed function");
        assert!(matches.next().is_none());
        item
    };
    let token = function("Token::is_expired()");
    let test = &report.symbols[token.next_test.unwrap()];
    assert_eq!(
        test.test.as_deref(),
        Some("fx-core::token::tests::token_roundtrip")
    );
    let execute = &report.symbols[token.next_scenario.unwrap()];
    assert!(execute.name.ends_with("execute()"));
    let handler = &report.symbols[execute.next_scenario.unwrap()];
    assert!(handler.name.ends_with("sign_in_handler()"));
    assert_eq!(
        handler.scenario,
        Some(path("api/tests/scenarios/sign_in.yaml"))
    );
    let implementation = function("<MemoryRepository as UserRepository>::find()");
    assert!(
        report.symbols[implementation.next_test.unwrap()]
            .name
            .ends_with("UserRepository::find()")
    );
    let health = function("health_handler()");
    assert!(health.has_check_path());
    assert!(health.next_test.is_none());
    assert_eq!(
        health.scenario,
        Some(path("api/tests/scenarios/sign_up.yaml"))
    );
    assert!(!function("::auth()").has_check_path());
    assert!(
        report
            .functions
            .iter()
            .all(|&index| report.symbols[index].test.is_none())
    );
    assert!(report.cycles.is_empty());
    assert!(report.history.is_none());
}

// Exercise the analysis commands on real code, including the common case
// where a boundary mistake survives even though a test calls the function.
fn review_evidence(dir: &Utf8Path) {
    use serde_json::Value;
    use std::fs;

    let invoke = |action: &str, args: &[&str], code: i32| {
        let output = Command::new(env!("CARGO_BIN_EXE_cargo-pion"))
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .args(["pion", action, "--include-untracked", "--format", "json"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(code),
            "{action}: {} {}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let lib = dir.join("core/src/lib.rs");
    let original = fs::read_to_string(&lib).unwrap()
        + r#"
pub const SCREEN:&str=include_str!("review.html");
#[test]
fn screen_is_embedded(){assert!(SCREEN.contains("review"));}
"#;
    fs::write(&lib, &original).unwrap();
    fs::write(dir.join("core/src/review.html"), "<dialog>review</dialog>").unwrap();
    let token = dir.join("core/src/token.rs");
    let before = fs::read_to_string(&token).unwrap();
    let preview = invoke("mutate", &["core/src/token.rs:9"], 0);
    assert!(preview["baseline_tests"].is_null());
    assert_eq!(preview["mutations"][0]["outcome"], "listed");

    let report = invoke(
        "mutate",
        &[
            "--execute",
            "--deny-survivors",
            "core/src/lib.rs",
            "core/src/token.rs",
        ],
        2,
    );
    assert_eq!(report["baseline_tests"], 7);
    let edits = report["mutations"].as_array().unwrap();
    assert_eq!(edits.len(), 2);
    assert_eq!(edits[0]["outcome"], "killed");
    assert!(
        edits[0]["failed_tests"][0]
            .as_str()
            .unwrap()
            .ends_with("screen_is_embedded")
    );
    assert_eq!(edits[1]["original"], ">");
    assert_eq!(edits[1]["replacement"], ">=");
    assert_eq!(edits[1]["outcome"], "survived");
    // The original fixture intentionally omits equality. Add a single
    // assertion in this copy and require the very same mutation to die.
    let assertion = "assert!(!Token { age: 1 }.is_expired());";
    let protected = before.replace(
        assertion,
        &format!("{assertion}\n        assert!(!Token {{ age: LIMIT }}.is_expired());"),
    );
    assert_ne!(protected, before);
    fs::write(&token, protected).unwrap();
    let protected_report = invoke(
        "mutate",
        &["--execute", "--deny-survivors", "core/src/token.rs:9"],
        0,
    );
    assert_eq!(protected_report["baseline_tests"], report["baseline_tests"]);
    let detected = &protected_report["mutations"][0];
    assert_eq!(detected["outcome"], "killed");
    assert!(
        detected["failed_tests"][0]
            .as_str()
            .unwrap()
            .ends_with("token_roundtrip")
    );
    fs::write(&token, &before).unwrap();
    fs::write(dir.join("mutations.json"), report.to_string()).unwrap();
    let trace = invoke("trace", &[], 0);
    assert_eq!(trace["baseline_tests"], 7);
    assert!(!trace["calls"].as_array().unwrap().is_empty());
    fs::write(dir.join("trace.json"), trace.to_string()).unwrap();
    assert_eq!(fs::read_to_string(&lib).unwrap(), original);
    assert_eq!(fs::read_to_string(&token).unwrap(), before);
    assert!(!dir.join("Cargo.lock").exists());

    fs::write(
        dir.join("policy.toml"),
        r#"
[[rules]]
id="token-to-root"
from="core/src/token.rs"
deny="core/src/lib.rs"
indirect=true
"#,
    )
    .unwrap();
    fs::write(
        dir.join("decisions.toml"),
        r#"
[[groups]]
id="expiry"
label="期限判定"
reason="トークンを検査する"
members=[{path="core/src/token.rs"}]
"#,
    )
    .unwrap();
    fs::write(dir.join("checks.toml"),r#"
[[checks]]
id="expiry-boundary"
invariant="An age equal to the limit remains valid. </script>"
inputs=[{kind="implementation",path="core/src/token.rs",symbol="fx-core::token::Token::is_expired()"}]
"#).unwrap();
    fs::write(
        dir.join("results.json"),
        r#"{"revision":"example","checks":{"expiry-boundary":"inconclusive"}}"#,
    )
    .unwrap();
}

fn assert_review_evidence(report: &serde_json::Value) {
    let q = &report["quality"];
    let id = report["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .position(|s| s["name"] == "fx-core::token::Token::is_expired()")
        .unwrap();
    let test = report["symbols"][id]["next_test"].as_u64().unwrap();
    assert_eq!(q["mutations"]["mutations"][1]["function"], id);
    assert_eq!(q["candidates"][0]["function"], id);
    assert_eq!(q["candidates"][0]["reasons"][0]["kind"], "survived");
    assert_eq!(q["trace"]["nodes"][id.to_string()]["hits"], 1);
    assert_eq!(q["trace"]["nodes"][id.to_string()]["tests"][0], test);
    for kind in ["single_tests", "observed_single_tests"] {
        let entries = q[kind].as_array().unwrap();
        assert!(entries.iter().any(|entry| {
            entry["test"] == test
                && entry["functions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|i| *i == id)
        }));
    }
    assert!(
        q["trace"]["links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|link| link["callee"] == id
                && link["caller"] == test
                && link["static_reference"] == true
                && link["hits"] == 1)
    );
    assert_eq!(
        q["functions"][id.to_string()]["test_witnesses"],
        serde_json::json!([test])
    );
    assert_eq!(q["rules"][0]["violations"], 1);
    assert_eq!(q["checks"][0]["result"]["outcome"], "inconclusive");
    assert_eq!(
        q["checks"][0]["inputs"][0]["functions"],
        serde_json::json!([id])
    );
    assert_eq!(q["timeline"].as_array().unwrap().len(), 2);
    assert!(
        q["timeline"][1]["delta"]["added_edges"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(q["inputs"][0]["target"], "core/src/review.html");
}

// The review tests use separate, disposable Git roots even when nested in
// another Cargo test run. The index is immutable and shared between cases.
struct ReviewCheckout(Utf8PathBuf);

impl ReviewCheckout {
    fn command(&self, name: &str) -> Command {
        let mut cmd = Command::new(name);
        cmd.current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE");
        cmd
    }

    fn new(case: &str) -> Self {
        use std::fs;
        // Use a subset of the fixture to check that other documents in
        // the same index cannot create edges or test paths in this workspace.
        let path = Utf8Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("space-{case}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let dir = Self(path);
        assert!(
            dir.command("git")
                .args(["init", "-q", "--template="])
                .status()
                .unwrap()
                .success()
        );
        fs::create_dir_all(dir.0.join("core/scenarios")).unwrap();
        fs::write(
            dir.0.join("Cargo.toml"),
            "[workspace]\nmembers = ['core', 'tools']\nresolver = '3'\n",
        )
        .unwrap();
        for file in [
            "core/Cargo.toml",
            "core/src/lib.rs",
            "core/src/token.rs",
            "core/src/config.rs",
            "tools/Cargo.toml",
            "tools/src/lib.rs",
            "tools/tests/test.rs",
        ] {
            fs::create_dir_all(dir.0.join(file).parent().unwrap()).unwrap();
            fs::copy(root().join(file), dir.0.join(file)).unwrap();
        }
        fs::write(dir.0.join(".gitignore"), "ignored.rs\n/target/\n").unwrap();
        dir
    }
}

impl Drop for ReviewCheckout {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn file_graph_diff_reach_and_line_impact_agree_on_a_new_module() {
    let repo = ReviewCheckout::new("diff");
    let git = |args: &[&str]| {
        let result = repo.command("git").args(args).output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    // HEAD contains the previous subset. The index is deliberately a
    // superset, so the comparison must respect HEAD's actual file list.
    // Include the lockfile so metadata lookup introduces no global change.
    assert!(
        repo.command("cargo")
            .args(["generate-lockfile", "--offline"])
            .status()
            .unwrap()
            .success()
    );
    git(&[
        "add",
        "Cargo.toml",
        "Cargo.lock",
        ".gitignore",
        "core/Cargo.toml",
        "core/src/lib.rs",
        "core/src/config.rs",
        "tools",
    ]);
    git(&[
        "-c",
        "user.name=Pion",
        "-c",
        "user.email=pion@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-qm",
        "Before the token module",
    ]);
    let cli = |args: &[&str]| {
        let result = repo
            .command(env!("CARGO_BIN_EXE_cargo-pion"))
            .arg("pion")
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    let reach = cli(&[
        "reach",
        "--base",
        "HEAD",
        "--package",
        "fx-core",
        "--package",
        "fx-tools",
    ]);
    assert!(
        reach.contains("fx-core: reached")
            && reach.contains("changed in fx-core: core/src/token.rs"),
        "{reach}"
    );
    assert!(reach.contains("fx-tools: not reached"), "{reach}");
    let index = index_file().to_str().unwrap();
    // The untracked file is in the index but has no Git diff hunks. A
    // plan must stay conservative and explain both prerequisites.
    let plan = cli(&["plan", "--base", "HEAD", "--scip", index]);
    assert!(
        plan.contains("fx-core (all tests)")
            && plan.contains("could not match the Git line diff to the index: core/src/token.rs"),
        "{plan}"
    );
    let output = cli(&["impact", "--scip", index, "core/src/token.rs:9"]);
    let impact: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(impact["tests"], 1, "{impact}");
    assert_eq!(impact["whole_crates"], 0);
    assert!(
        impact["definition"]
            .as_str()
            .unwrap()
            .contains("is_expired")
    );
    cli(&[
        "space",
        "--scip",
        index,
        "--base-scip",
        index,
        "--include-untracked",
        "--output",
        "target/comparison.html",
    ]);
    let html = std::fs::read_to_string(repo.0.join("target/comparison.html")).unwrap();
    let workspace = embedded(&html, "workspace");
    let delta = &workspace["dependency_changes"];
    assert_eq!(delta["removed"], serde_json::json!([]));
    assert!(
        delta["added"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e[0] == "core/src/token.rs"
                && e[1] == "core/src/lib.rs"
                && e[2].as_u64().unwrap() > 0),
        "{delta}"
    );
}

fn embedded(html: &str, id: &str) -> serde_json::Value {
    let start = format!(r#"<script id="{id}" type="application/json">"#);
    let field = html
        .split_once(&start)
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0;
    serde_json::from_str(field).unwrap()
}

fn compile_space(sources: &[&str]) -> String {
    let result = Command::new("node")
        .args([
            "--experimental-strip-types",
            "scripts/compile-space.mts",
            "-",
        ])
        .args(sources)
        .output()
        .expect("compile the Space scripts");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn space_and_cli_agree_on_an_uncommitted_workspace_with_partial_index_coverage() {
    use serde_json::{Value, json};
    use std::fs;
    let repo = ReviewCheckout::new("review");
    let dir = repo.0.clone();
    let command = |name: &str| repo.command(name);
    fs::write(dir.join("core/src/ignored.rs"), "// excluded source").unwrap();
    fs::write(dir.join("core/src/new.rs"), "// new </script> source").unwrap();
    fs::write(
        dir.join("core/scenarios/unknown.yaml"),
        "- request:\n    method: POST\n    url: /unknown\n",
    )
    .unwrap();

    review_evidence(&dir);
    let baseline = command(env!("CARGO_BIN_EXE_cargo-pion"))
        .args(["pion", "insights", "--scip"])
        .arg(index_file())
        .args(["--format", "json", "--label", "before"])
        .output()
        .unwrap();
    assert!(
        baseline.status.success(),
        "{}",
        String::from_utf8_lossy(&baseline.stderr)
    );
    fs::write(dir.join("before.json"), baseline.stdout).unwrap();
    let pion = |action: &str| {
        let mut cmd = command(env!("CARGO_BIN_EXE_cargo-pion"));
        cmd.args(["pion", action, "--scip"])
            .arg(index_file())
            .args([
                "--history",
                "10",
                "--scenarios",
                "core/scenarios",
                "--policy",
                "policy.toml",
                "--responsibilities",
                "decisions.toml",
                "--checks",
                "checks.toml",
                "--check-results",
                "results.json",
                "--trace",
                "trace.json",
                "--mutations",
                "mutations.json",
                "--snapshot",
                "before.json",
                "--label",
                "after",
            ]);
        cmd
    };
    let output = pion("insights")
        .args(["--format", "json", "--scenarios", "core/scenarios"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_review_evidence(&report);
    assert_eq!(report["files"].as_array().unwrap().len(), 5);
    assert_eq!(report["history"]["inspected"], 0);
    assert_eq!(report["scenarios"], 1);
    assert_eq!(report["scenario_diagnostics"][0]["reason"], "no_handler");
    assert_eq!(report["untraced_scenarios"], 1);
    let symbols = report["symbols"].as_array().unwrap();
    assert!(
        symbols
            .iter()
            .all(|s| s["scenario"].is_null() && s["next_scenario"].is_null())
    );
    // This path depends on reading the source as well as the SCIP index.
    // Both the command and Space must recognize the same receiver type.
    let equality = symbols
        .iter()
        .find(|s| s["name"] == "fx-tools::equality!")
        .unwrap();
    let receiver = &symbols[equality["next_test"].as_u64().unwrap() as usize];
    assert_eq!(receiver["name"], "fx-tools::Size");
    let test = &symbols[receiver["next_test"].as_u64().unwrap() as usize];
    assert_eq!(test["test"], "fx-tools::compares_sizes");
    // Check the default text report too. JSON can remain correct even
    // when a section disappears from the user-facing review.
    let output = pion("insights").args(["--limit", "2"]).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    for evidence in [
        "Refactoring candidates",
        "is_expired",
        "Only one reachable Rust test",
        "Only one observed Rust test",
        "core/src/review.html",
        "token-to-root",
        "violations: 1",
        "> -> >=  Survived",
        "expiry-boundary",
        "Inconclusive @ example",
        "Runtime sample (7 tests",
        "Dependency history",
        "before  ",
        "after  ",
    ] {
        assert!(text.contains(evidence), "missing {evidence:?} in {text}");
    }

    let mut space = pion("space");
    space.args(["--output", "space.html"]);
    assert!(space.status().unwrap().success());
    assert!(
        !fs::read_to_string(dir.join("space.html"))
            .unwrap()
            .contains("new.rs")
    );
    // Exercise the typed plan and the review in the same generated page.
    let mut roles = pion::plan::InputRoles::default();
    roles.documentation.insert(path("tools/README.md"));
    roles
        .integrations
        .insert(path("tools/tests/test.rs"), ["test".to_string()].into());
    let plan = Fixture::load().plan_with_roles(
        BTreeMap::from([
            (
                path("core/src/token.rs"),
                vec![edit("core/src/token.rs", "self.age > LIMIT")],
            ),
            (path("tools/README.md"), vec![]),
            (path("tools/tests/test.rs"), vec![]),
        ]),
        &roles,
    );
    fs::write(dir.join("plan.json"), serde_json::to_vec(&plan).unwrap()).unwrap();
    assert!(
        space
            .args(["--include-untracked", "--plan", "plan.json"])
            .status()
            .unwrap()
            .success()
    );
    let html = fs::read_to_string(dir.join("space.html")).unwrap();
    // Embedded JSON can be correct even when the entire interactive review
    // was lost. Check the generated markup, including the trigger and body.
    assert!(html.contains(r#"id="browse-insights""#));
    let (_, review) = html
        .split_once(r#"<dialog id="insights""#)
        .expect("the design review dialog must ship with the map");
    let (body, script) = review.split_once("</dialog>").expect("complete dialog");
    for control in [
        "insights-title",
        "insights-query",
        "insights-list",
        "insights-detail",
    ] {
        assert!(body.contains(&format!(r#"id="{control}""#)), "{control}");
    }
    assert!(
        html.contains("function buildWorkspaceFileGraph(")
            && html.contains("function pionInsights(")
            && html.contains("function pionQuality(")
            && html.contains("function pionDesign(")
            && html.contains("function pionSimilarity("),
        "review scripts must be embedded"
    );
    for view in [
        "files",
        "modules",
        "similarity",
        "resources",
        "connections",
        "groups",
        "cycles",
        "functions",
        "pairs",
        "candidates",
        "singles",
        "inputs",
        "timeline",
        "rules",
        "mutations",
        "trace",
        "checks",
    ] {
        assert!(body.contains(&format!(r#"data-view="{view}""#)), "{view}");
    }
    // A shared Cargo output directory can leave scripts from a different
    // revision in an otherwise current HTML page. Check the executable script.
    let current = compile_space(&[
        "src/space/map.ts",
        "src/space/galaxy.ts",
        "src/space/similarity.ts",
        "src/space/design.ts",
        "src/space/quality.ts",
        "src/space/insights.ts",
        "src/space/workbench.ts",
    ]);
    assert!(
        script.contains(&format!("<script>\n{current}\n</script>")),
        "embedded Space scripts must match the current TypeScript sources"
    );
    assert!(script.contains("pionInsights();"));
    if let Some(output) = std::env::var_os("PION_SPACE_SMOKE_HTML") {
        let (page, end) = html.rsplit_once("</body>").expect("HTML body");
        let probe = compile_space(&["tests/browser/space.ts"]);
        fs::write(
            output,
            format!("{page}<script>{probe}</script></body>{end}"),
        )
        .unwrap();
    }
    let workspace = embedded(&html, "workspace");
    assert_eq!(workspace["insights"], report);
    let plan = embedded(&html, "pion-test-plan");
    assert_eq!(plan["narrowed_tests"], 2);
    assert_eq!(plan["documentation"], json!(["tools/README.md"]));
    assert!(
        plan["crates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["package"] == "fx-tools" && c["integration"] == json!(["test"]))
    );
    assert_eq!(
        plan["scenarios"][0]["path"],
        "api/tests/scenarios/sign_in.yaml"
    );
    assert!(
        report["quality"]["similarity"]["pairs"]
            .as_array()
            .is_some_and(|pairs| !pairs.is_empty())
    );
    assert_eq!(workspace["changed_rust_paths"].as_array().unwrap().len(), 6);
    let sources = embedded(&html, "source-snapshot");
    assert_eq!(sources["0"]["src/new.rs"], json!("// new </script> source"));
    assert!(sources["0"].get("src/ignored.rs").is_none());

    // Stale execution results remain visible as diagnostics. They must not
    // be attributed to a definition with the same name and a different body.
    let token = dir.join("core/src/token.rs");
    fs::write(
        &token,
        fs::read_to_string(&token)
            .unwrap()
            .replace("self.age > LIMIT", "self.age >= LIMIT"),
    )
    .unwrap();
    let stale = pion("insights")
        .args(["--deny-violations", "--format", "json"])
        .output()
        .unwrap();
    assert_eq!(
        stale.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&stale.stderr)
    );
    let stale: Value = serde_json::from_slice(&stale.stdout).unwrap();
    let quality = &stale["quality"];
    assert_eq!(quality["trace"]["stale"], json!(["core/src/token.rs"]));
    assert_eq!(quality["mutations"]["mutations"][1]["current"], false);
    assert!(quality["mutations"]["mutations"][1]["function"].is_null());
    assert!(!quality["candidates"].as_array().unwrap().iter().any(|c| {
        c["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "survived")
    }));
}

#[test]
fn a_trait_impl_reaches_callers_of_the_trait_method() {
    let fixture = Fixture::load();
    // `SignIn::execute` calls `find` on `&dyn UserRepository`, never on
    // `MemoryRepository` by name.
    let plan = fixture.plan_edit("auth/src/repo.rs", "Some(id)");

    assert_eq!(selected(&plan), ["fx-auth: tests::rejects_expired_token"]);
    assert_eq!(scenarios(&plan), ["sign_in.yaml"]);
}

#[test]
fn a_default_trait_method_reaches_unit_and_integration_tests() {
    let fixture = Fixture::load();
    let plan = fixture.plan_edit("auth/src/repo.rs", "id > 0");

    assert_eq!(
        selected(&plan),
        ["fx-auth: sign_up_flow", "fx-auth: tests::creates_user"]
    );
    assert_eq!(scenarios(&plan), ["sign_up.yaml"]);
}

#[test]
fn a_struct_field_reaches_everything_that_uses_the_struct() {
    let fixture = Fixture::load();
    let plan = fixture.plan_edit("core/src/token.rs", "pub age: u32");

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
    let fixture = Fixture::load();
    let plan = fixture.plan_edit("api/src/lib.rs", "true");

    // `health_handler` has no unit test; `sign_up.yaml` requests
    // `/v1/health/{{vars.probe}}`.
    assert!(plan.crates.is_empty());
    assert_eq!(scenarios(&plan), ["sign_up.yaml"]);
    let reasons = &plan.scenarios[&path("api/tests/scenarios/sign_up.yaml")];
    assert!(matches!(reasons[..], [ScenarioReason::Reaches { .. }]));
}

#[test]
fn an_attributed_production_edit_with_no_runnable_references_falls_back() {
    let fixture = Fixture::load();
    let plan = fixture.plan_edit("core/src/lib.rs", "pub fn core()");

    assert_eq!(selected(&plan), ["fx-api: *", "fx-auth: *", "fx-core: *"]);
    let core = fixture.graph.package("fx-core").unwrap();
    assert_eq!(
        plan.crates[&core].reasons,
        [Reason::FellBack {
            cause: FallbackCause::NoRunnableReferences,
        }]
    );
    assert_eq!(scenarios(&plan), ["sign_in.yaml", "sign_up.yaml"]);
}

#[test]
fn a_traced_edit_in_the_same_file_does_not_hide_an_untraced_one() {
    let fixture = Fixture::load();
    let file = "core/src/lib.rs";
    let plan = fixture.plan_lines(
        file,
        ["pub const LIMIT:", "pub fn core()"]
            .into_iter()
            .map(|needle| edit(file, needle))
            .collect(),
    );
    assert_eq!(selected(&plan), ["fx-api: *", "fx-auth: *", "fx-core: *"]);
    let core = fixture.graph.package("fx-core").unwrap();
    assert_eq!(plan.crates[&core].traced_tests.len(), 1);
    assert_eq!(scenarios(&plan), ["sign_in.yaml", "sign_up.yaml"]);
}

fn edit(file: &str, needle: &str) -> ChangedLine {
    ChangedLine {
        line: line_of(file, needle),
        gap_to: None,
        text: Some(needle.into()),
        addition_only: false,
    }
}

#[test]
fn unrelated_tests_and_scenarios_do_not_mask_an_untraced_edit() {
    let fixture = Fixture::load();
    let api = "api/src/lib.rs";
    let token = "core/src/token.rs";
    let plan = fixture.plan_changes(BTreeMap::from([
        (path(api), vec![edit(api, "pub fn api()")]),
        (path(token), vec![edit(token, "self.age > LIMIT")]),
    ]));
    assert_eq!(
        selected(&plan),
        [
            "fx-api: *",
            "fx-auth: tests::rejects_expired_token",
            "fx-core: token::tests::token_roundtrip",
        ]
    );
    assert_eq!(scenarios(&plan), ["sign_in.yaml", "sign_up.yaml"]);
}

#[test]
fn two_edits_sharing_the_same_tests_stay_narrow() {
    let fixture = Fixture::load();
    let lib = "core/src/lib.rs";
    let token = "core/src/token.rs";
    let plan = fixture.plan_changes(BTreeMap::from([
        (path(lib), vec![edit(lib, "pub const LIMIT:")]),
        (path(token), vec![edit(token, "self.age > LIMIT")]),
    ]));
    assert_eq!(
        selected(&plan),
        [
            "fx-auth: tests::rejects_expired_token",
            "fx-core: token::tests::token_roundtrip",
        ]
    );
    assert_eq!(scenarios(&plan), ["sign_in.yaml"]);
}

#[test]
fn a_whole_crate_elsewhere_does_not_hide_an_untraced_edit() {
    let fixture = Fixture::load();
    let lib = "core/src/lib.rs";
    let plan = fixture.plan_changes(BTreeMap::from([
        (path(lib), vec![edit(lib, "pub fn core()")]),
        (path("tools/src/new.rs"), vec![]),
    ]));
    assert_eq!(
        selected(&plan),
        ["fx-api: *", "fx-auth: *", "fx-core: *", "fx-tools: *"]
    );
}

#[test]
fn two_checks_can_cover_an_edit_each_without_widening_the_plan() {
    let fixture = Fixture::load();
    let api = "api/src/lib.rs";
    let token = "core/src/token.rs";
    let plan = fixture.plan_changes(BTreeMap::from([
        (path(api), vec![edit(api, "pub fn health_handler")]),
        (path(token), vec![edit(token, "self.age > LIMIT")]),
    ]));
    assert_eq!(
        selected(&plan),
        [
            "fx-auth: tests::rejects_expired_token",
            "fx-core: token::tests::token_roundtrip",
        ]
    );
    assert_eq!(scenarios(&plan), ["sign_in.yaml", "sign_up.yaml"]);
}

#[test]
fn a_scenario_runs_when_its_route_constant_or_registration_changes() {
    let fixture = Fixture::load();
    for line in ["const SIGN_IN_PATH", ".route(SIGN_IN_PATH"] {
        let plan = fixture.plan_edit("api/src/router.rs", line);
        assert_eq!(scenarios(&plan), ["sign_in.yaml"]);
        let reasons = &plan.scenarios[&path("api/tests/scenarios/sign_in.yaml")];
        assert!(matches!(
            reasons[..],
            [ScenarioReason::RouteRegistrationChanged { .. }]
        ));
    }
}

#[test]
fn unresolved_requests_are_reported_by_distinct_scenario_count() {
    let mut fixture = Fixture::load();
    let routes = pion::routes::RouteTable::default();
    for (file, document) in [
        (
            "a.yaml",
            r#"
steps:
  - request:
      method: GET
      url: https://example.test/v1/unknown?ignored=1
  - request:
      method: GET
      url: /v1/unknown
  - request:
      method: POST
      url: /graphql
      body:
        query: 'query { absentResolver { id } }'
"#,
        ),
        (
            "b.yaml",
            r#"
steps:
  - request:
      method: GET
      url: /v1/unknown
  - request:
      url: /v1/missing-method
"#,
        ),
    ] {
        let path = path(&format!("api/tests/scenarios/{file}"));
        let package = fixture.graph.owner_of(&path).cloned();
        fixture.scenarios.push(Scenario::resolve(
            path,
            package,
            &scenario::ScenarioRequests::read(document),
            &routes,
            &fixture.symbols,
        ));
    }

    let plan = fixture.plan_edit("api/src/lib.rs", "true");
    for file in ["a.yaml", "b.yaml"] {
        let reasons = &plan.scenarios[&path(&format!("api/tests/scenarios/{file}"))];
        assert!(matches!(reasons[..], [ScenarioReason::Untraced { .. }]));
    }
    let unchanged = fixture.plan_lines("README.md", Vec::new());
    assert!(unchanged.scenarios.is_empty());
    assert_eq!(unchanged.scenario_diagnostics, plan.scenario_diagnostics);
    let json = serde_json::to_value(&plan).expect("serializes");
    assert_eq!(
        json["scenario_diagnostics"],
        serde_json::json!([
            {
                "reason": "no_handler", "method": "GET", "path": "/v1/unknown",
                "scenarios": ["api/tests/scenarios/a.yaml", "api/tests/scenarios/b.yaml"]
            },
            {
                "reason": "graphql_field_not_found", "method": "POST", "path": "/graphql",
                "field": "absentResolver", "scenarios": ["api/tests/scenarios/a.yaml"]
            },
            {
                "reason": "unreadable_request", "path": "/v1/missing-method",
                "scenarios": ["api/tests/scenarios/b.yaml"]
            }
        ])
    );
    assert_eq!(
        serde_json::from_value::<TestPlan>(json).expect("reads"),
        plan
    );
}

#[test]
fn a_line_outside_every_definition_falls_back_to_the_crate() {
    let fixture = Fixture::load();
    let plan = fixture.plan_edit("core/src/token.rs", "use crate::LIMIT;");

    assert_eq!(selected(&plan), ["fx-api: *", "fx-auth: *", "fx-core: *"]);
    let core = fixture.graph.owner_of(&path("core/src/token.rs")).unwrap();
    assert_eq!(
        plan.crates[core].reasons,
        [Reason::FellBack {
            cause: FallbackCause::OutsideDefinitions {
                path: path("core/src/token.rs"),
                line: 1
            }
        }]
    );
    // fx-api runs everything, so its scenarios cannot be narrowed either.
    assert_eq!(scenarios(&plan), ["sign_in.yaml", "sign_up.yaml"]);
}

#[test]
fn a_mixed_edit_retains_traced_tests_without_changing_the_full_plan() {
    let fixture = Fixture::load();
    let file = "core/src/token.rs";
    let plan = fixture.plan_lines(
        file,
        ["use crate::LIMIT;", "pub fn is_expired"]
            .into_iter()
            .map(|needle| ChangedLine {
                line: line_of(file, needle),
                gap_to: None,
                text: None,
                addition_only: false,
            })
            .collect(),
    );

    assert_eq!(selected(&plan), ["fx-api: *", "fx-auth: *", "fx-core: *"]);
    let auth = fixture.graph.package("fx-auth").unwrap();
    assert_eq!(
        plan.crates[&auth]
            .traced_tests
            .iter()
            .map(|test| test.as_str())
            .collect::<Vec<_>>(),
        ["tests::rejects_expired_token"]
    );
}

#[test]
fn an_added_blank_line_between_items_selects_nothing() {
    let fixture = Fixture::load();
    let between_items = line_of("core/src/token.rs", "impl Token {") - 1;
    let plan = fixture.plan_lines(
        "core/src/token.rs",
        vec![ChangedLine {
            line: between_items,
            gap_to: None,
            text: Some(String::new()),
            addition_only: true,
        }],
    );

    assert!(plan.crates.is_empty());
    assert!(plan.scenarios.is_empty());
}

#[test]
fn a_file_missing_from_the_index_falls_back_to_the_crate() {
    let fixture = Fixture::load();
    let plan = fixture.plan_lines("tools/src/brand_new.rs", vec![]);

    assert_eq!(selected(&plan), ["fx-auth: *", "fx-tools: *"]);
}

#[test]
fn a_changed_scenario_selects_itself_and_no_crate() {
    let fixture = Fixture::load();
    let changes = ChangeSet::classify([path("api/tests/scenarios/sign_in.yaml")], &fixture.graph);
    let plan = Planner::new(&fixture.graph)
        .with_scenarios(&fixture.scenarios, &fixture.scenario_roots)
        .plan(&changes)
        .expect("plan");

    assert!(plan.crates.is_empty());
    assert_eq!(scenarios(&plan), ["sign_in.yaml"]);
    assert_eq!(
        plan.scenarios[&path("api/tests/scenarios/sign_in.yaml")],
        [ScenarioReason::FileChanged]
    );
}

#[test]
fn the_filterset_names_tests_inside_narrowed_crates() {
    let fixture = Fixture::load();
    let plan = fixture.plan_edit("auth/src/repo.rs", "Some(id)");

    assert_eq!(
        plan.nextest_filterset().as_deref(),
        Some("(package(=fx-auth) & (test(=tests::rejects_expired_token)))")
    );
    assert!(plan.selects("fx-auth", "tests::rejects_expired_token"));
    assert!(!plan.selects("fx-auth", "tests::creates_user"));
}

#[test]
fn a_lockfile_change_with_no_package_difference_selects_nothing() {
    let fixture = Fixture::load();
    let changes = ChangeSet::classify([path("Cargo.lock")], &fixture.graph);
    let unchanged = LockChange::Packages(vec![]);
    let plan = Planner::new(&fixture.graph)
        .with_lock_change(&unchanged)
        .plan(&changes)
        .expect("plan");

    assert!(plan.crates.is_empty());
}

#[test]
fn a_lockfile_package_the_graph_does_not_know_selects_every_crate() {
    let fixture = Fixture::load();
    let changes = ChangeSet::classify([path("Cargo.lock")], &fixture.graph);
    let unknown = LockChange::Packages(vec![LockedPackage {
        name: "not-a-dependency".into(),
        version: "1.0.0".into(),
        source: Some("registry+https://github.com/rust-lang/crates.io-index".into()),
        checksum: None,
    }]);
    let plan = Planner::new(&fixture.graph)
        .with_lock_change(&unknown)
        .plan(&changes)
        .expect("plan");

    assert_eq!(
        selected(&plan),
        ["fx-api: *", "fx-auth: *", "fx-core: *", "fx-tools: *"]
    );
}

/// A change that has no line of its own in the indexed revision: it sits
/// between two lines.
fn gap(after_line: u32, added: Option<&str>) -> ChangedLine {
    ChangedLine {
        line: after_line,
        gap_to: Some(after_line + 1),
        text: added.map(str::to_owned),
        addition_only: added.is_some(),
    }
}

#[test]
fn lines_inserted_inside_a_function_change_that_function() {
    let fixture = Fixture::load();
    // Planned against an index of the base revision: the new lines go
    // between two lines of `is_expired`.
    let signature = line_of("core/src/token.rs", "pub fn is_expired");
    let plan = fixture.plan_lines(
        "core/src/token.rs",
        vec![gap(signature, Some("        let limit = LIMIT;"))],
    );

    assert_eq!(
        selected(&plan),
        [
            "fx-auth: tests::rejects_expired_token",
            "fx-core: token::tests::token_roundtrip",
        ]
    );
}

#[test]
fn an_item_inserted_between_items_falls_back_to_the_crate() {
    let fixture = Fixture::load();
    // After the closing brace of `struct Token`, before `impl Token`.
    let between_items = line_of("core/src/token.rs", "impl Token {") - 2;
    let plan = fixture.plan_lines(
        "core/src/token.rs",
        vec![gap(between_items, Some("pub fn brand_new() {}"))],
    );

    assert_eq!(selected(&plan), ["fx-api: *", "fx-auth: *", "fx-core: *"]);
}

#[test]
fn a_comment_inserted_between_items_selects_nothing() {
    let fixture = Fixture::load();
    let between_items = line_of("core/src/token.rs", "impl Token {") - 2;
    let plan = fixture.plan_lines(
        "core/src/token.rs",
        vec![gap(between_items, Some("\n// Tokens expire.\n"))],
    );

    assert!(plan.crates.is_empty());
}

#[test]
fn one_plan_gives_every_later_job_its_inputs() {
    let fixture = Fixture::load();
    let plan = fixture.plan_edit("core/src/token.rs", "self.age > LIMIT");
    let outputs: BTreeMap<&str, String> = plan.github_outputs().into_iter().collect();

    assert_eq!(outputs["any"], "true");
    assert_eq!(outputs["packages"], r#"["fx-auth","fx-core"]"#);
    assert_eq!(
        outputs["filtersets"],
        concat!(
            r#"{"fx-auth":"(package(=fx-auth) & (test(=tests::rejects_expired_token)))","#,
            r#""fx-core":"(package(=fx-core) & (test(=token::tests::token_roundtrip)))"}"#
        )
    );
    assert_eq!(
        outputs["scenarios"],
        r#"["api/tests/scenarios/sign_in.yaml"]"#
    );
    assert_eq!(outputs["uncovered"], "[]");
    // Step outputs are one line each.
    assert!(outputs.values().all(|value| !value.contains('\n')));
}

#[test]
fn a_plan_that_selects_nothing_says_so() {
    let fixture = Fixture::load();
    let changes = ChangeSet::classify([path("docs/guide.md")], &fixture.graph);
    let plan = Planner::new(&fixture.graph).plan(&changes).expect("plan");
    let outputs: BTreeMap<&str, String> = plan.github_outputs().into_iter().collect();

    assert_eq!(outputs["any"], "false");
    assert_eq!(outputs["packages"], "[]");
    assert_eq!(outputs["filterset"], "");
    assert_eq!(outputs["matrix"], r#"{"include":[]}"#);
    assert_eq!(outputs["uncovered"], r#"["docs/guide.md"]"#);
}

#[test]
fn narrowed_crates_become_a_cargo_test_invocation_with_exact_names() {
    let fixture = Fixture::load();
    let plan = fixture.plan_edit("core/src/token.rs", "self.age > LIMIT");

    assert_eq!(
        plan.cargo_test_arguments(),
        [[
            "--package",
            "fx-auth",
            "--package",
            "fx-core",
            "--",
            "--exact",
            "tests::rejects_expired_token",
            "token::tests::token_roundtrip",
        ]]
    );
}
