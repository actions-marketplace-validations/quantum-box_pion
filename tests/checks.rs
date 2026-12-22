use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

struct Repository(PathBuf);

impl Repository {
    fn new() -> Self {
        // Parallel tests can read the same clock tick. Reserve each directory
        // exclusively, also skipping leftovers from a previous process.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("pion-checks-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => break path,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("could not create {}: {e}", path.display()),
            }
        };
        let repo = Self(root);
        for (path, text) in [
            (
                "Cargo.toml",
                "[workspace]\nmembers = ['app']\nresolver = '2'\n",
            ),
            (
                "app/Cargo.toml",
                "[package]\nname = 'fixture'\nversion = '0.0.0'\n",
            ),
            ("app/src/lib.rs", "pub fn decision() -> bool { true }\n"),
            ("other/model.tla", "Model contents\n"),
            ("other/spec.md", "Specification\n"),
            (".gitignore", "/target/\n/ignored.cfg\n"),
            (
                "checks.toml",
                r#"
[[checks]]
id = "model"
inputs = [
  { kind = "implementation", path = "./app/src/lib.rs" },
  { kind = "model", path = "other/" },
  { kind = "specification", path = "other/spec.md" },
]
"#,
            ),
        ] {
            repo.write(path, text);
        }
        repo.command("cargo", &["generate-lockfile"]);
        repo.command("git", &["init", "-q", "--template="]);
        repo.command("git", &["add", "."]);
        repo.command(
            "git",
            &[
                "-c",
                "user.name=Pion",
                "-c",
                "user.email=pion@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "Baseline",
            ],
        );
        repo
    }

    fn write(&self, path: &str, contents: &str) {
        let file = self.0.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, contents).unwrap();
    }

    fn command(&self, executable: impl AsRef<Path>, args: &[&str]) -> String {
        let output = Command::new(executable.as_ref())
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn pion(&self, args: &[&str]) -> String {
        self.command(env!("CARGO_BIN_EXE_cargo-pion"), args)
    }

    fn plan(&self, extra: &[&str]) -> Value {
        let mut args = vec![
            "pion",
            "plan",
            "--base",
            "HEAD",
            "--checks",
            "checks.toml",
            "--format",
            "json",
        ];
        args.extend_from_slice(extra);
        serde_json::from_str(&self.pion(&args)).unwrap()
    }
}

impl Drop for Repository {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn space_offers_the_design_review_and_index_instructions_without_an_index() {
    // Keep this regression check independent of rust-analyzer, the recorded
    // fixtures and the presence of review data in the embedded JSON.
    let repo = Repository::new();
    repo.pion(&["pion", "space"]);
    let html = fs::read_to_string(repo.0.join("target/pion/space.html")).unwrap();
    let trigger = html
        .split_once(r#"<button id="browse-insights""#)
        .expect("design review button")
        .1
        .split_once("</button>")
        .unwrap()
        .0;
    assert!(trigger.contains(r#"aria-controls="insights""#));
    assert!(!trigger.contains("hidden") && !trigger.contains("disabled"));
    let dialog = html
        .split_once(r#"<dialog id="insights""#)
        .expect("the button needs its design review dialog")
        .1
        .split_once("</dialog>")
        .unwrap()
        .0;
    assert!(dialog.contains(r#"id="insights-start""#));
    assert!(dialog.contains("cargo pion index"));
    assert!(dialog.contains("cargo pion space --scip"));
    // Keep the fast check useful when SCIP indexing is too expensive
    // for a local iteration. The browser test also exercises these views.
    let script_body = html
        .split_once("<script>")
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0;
    assert!(
        script_body.contains("pionInsights();") && script_body.contains("browse-insights"),
        "missing review wiring"
    );
    for script in [
        "buildWorkspaceFileGraph",
        "drawChangeSummary",
        "createGalaxyScene",
        "drawConstellation",
        "pionWorkbench",
        "pionInsights",
        "pionQuality",
        "pionDesign",
        "pionSimilarity",
    ] {
        assert!(
            script_body.contains(&format!("function {script}(")),
            "missing {script}"
        );
    }
    for view in ["modules", "similarity", "functions"] {
        assert!(
            dialog.contains(&format!(r#"data-view="{view}""#)),
            "missing {view} tab"
        );
    }
    assert!(!html.contains("dataset.pionReview"));
}

#[test]
fn run_reports_a_changed_model_even_when_no_rust_test_is_selected() {
    let repo = Repository::new();
    let run = || {
        let result = Command::new(env!("CARGO_BIN_EXE_cargo-pion"))
            .current_dir(&repo.0)
            .args(["pion", "run", "--base", "HEAD", "--checks", "checks.toml"])
            .output()
            .unwrap();
        let diagnostic = String::from_utf8(result.stderr).unwrap();
        assert!(result.status.success(), "{diagnostic}");
        assert!(result.stdout.is_empty());
        diagnostic
    };
    assert!(!run().contains("external verification job"));
    repo.write("other/model.tla", "Updated state model\n");
    let message = run();
    assert!(
        message.contains("selected external verification job model (run it separately)"),
        "{message}"
    );
    assert!(message.contains("no Rust test is affected"), "{message}");
}

#[test]
fn declared_checks_explain_matches_and_conservative_fallbacks() {
    let repo = Repository::new();
    let unchanged = repo.plan(&["--head", "HEAD"]);
    assert_eq!(unchanged["checks"]["model"]["selected"], false);
    assert_eq!(
        unchanged["checks"]["model"]["reasons"],
        serde_json::json!([])
    );

    repo.write("app/src/lib.rs", "pub fn decision() -> bool { false }\n");
    let implementation = repo.plan(&[]);
    assert_eq!(
        implementation["checks"]["model"]["reasons"][0]["kind"],
        "implementation"
    );
    repo.command("git", &["restore", "app/src/lib.rs"]);

    repo.write("other/model.tla", "Revised model contents\n");
    let model = repo.plan(&[]);
    assert_eq!(model["checks"]["model"]["selected"], true);
    assert_eq!(model["checks"]["model"]["reasons"][0]["input"], "other");
    assert_eq!(
        model["checks"]["model"]["reasons"][0]["path"],
        "other/model.tla"
    );
    let text = repo.pion(&["pion", "plan", "--base", "HEAD", "--checks", "checks.toml"]);
    assert!(
        text.contains("verification check model (selected)"),
        "{text}"
    );
    assert!(
        text.contains("other/model.tla changed under model input other"),
        "{text}"
    );
    assert_eq!(model["uncovered"], serde_json::json!([]));
    repo.write("target/plan.json", &model.to_string());
    let outputs = repo.pion(&[
        "pion",
        "render",
        "--plan",
        "target/plan.json",
        "--format",
        "github-output",
    ]);
    assert!(outputs.lines().any(|line| line == r#"checks=["model"]"#));
    assert!(outputs.lines().any(|line| line == "any=true"));
    let markdown = repo.pion(&[
        "pion",
        "render",
        "--plan",
        "target/plan.json",
        "--format",
        "github-summary",
    ]);
    assert!(markdown.contains("other/model.tla changed under model input other"));
    repo.command("git", &["restore", "other/model.tla"]);

    repo.write("shared/unknown.sql", "An unclassified input\n");
    let unknown = repo.plan(&[]);
    assert_eq!(
        unknown["checks"]["model"]["reasons"][0]["reason"],
        "unclassified_change"
    );
    fs::remove_file(repo.0.join("shared/unknown.sql")).unwrap();

    fs::remove_file(repo.0.join("other/spec.md")).unwrap();
    let missing = repo.plan(&[]);
    let reasons = missing["checks"]["model"]["reasons"].as_array().unwrap();
    assert!(reasons.iter().any(
        |reason| reason["reason"] == "input_unavailable" && reason["input"] == "other/spec.md"
    ));

    repo.command("git", &["restore", "other/spec.md"]);
    repo.write("ignored.cfg", "Generated on this machine\n");
    repo.write(
        "target/generated.toml",
        r#"
[[checks]]
id = "generated-config"
inputs = [{ kind = "build", path = "ignored.cfg" }]
"#,
    );
    let generated: Value = serde_json::from_str(&repo.pion(&[
        "pion",
        "plan",
        "--base",
        "HEAD",
        "--checks",
        "target/generated.toml",
        "--format",
        "json",
    ]))
    .unwrap();
    assert_eq!(
        generated["checks"]["generated-config"]["reasons"],
        serde_json::json!([
            { "reason": "input_unavailable", "input": "ignored.cfg" }
        ])
    );
}

#[test]
fn traces_a_cargo_binary_to_the_test_that_launched_it() {
    let repo = Repository::new();
    repo.write(
        "app/src/lib.rs",
        "pub fn decision() -> bool { true }\n#[test] fn direct(){assert!(decision());}\n",
    );
    repo.write(
        "app/src/main.rs",
        r#"fn main() {
    let result = fixture::decision();
    println!("{result}");
}"#,
    );
    repo.write(
        "app/tests/launch.rs",
        r#"use std::process::{Command, Output};
fn invoke() -> Output {
    Command::new(env!("CARGO_BIN_EXE_fixture")).output().unwrap()
}
#[test]
fn real_cli() {
    assert_eq!(invoke().stdout, b"true\n");
}"#,
    );
    // This crate lives under the workspace but is not one of its members.
    repo.write("app/fixtures/nested/Cargo.toml", "[workspace]\n");
    repo.write("app/fixtures/nested/src/lib.rs", "fn never_traced(){}");
    let data: Value = serde_json::from_str(&repo.pion(&[
        "pion",
        "trace",
        "--include-untracked",
        "--format",
        "json",
    ]))
    .unwrap();
    let probes = data["probes"].as_array().unwrap();
    let id = |name: &str| probes.iter().position(|p| p["name"] == name).unwrap();
    assert!(!probes.iter().any(|p| p["name"] == "never_traced"));
    let calls = data["calls"].as_array().unwrap();
    assert!(calls.iter().any(|call| call["test"] == id("real_cli")
        && call["via_command"] == true
        && call["caller"] == id("invoke")
        && call["callee"] == id("main")));
    assert!(calls.iter().any(|call| call["test"] == id("real_cli")
        && call["via_command"] == false
        && call["caller"] == id("main")
        && call["callee"] == id("decision")));
    assert_eq!(data["baseline_tests"], 2);
    repo.command("git", &["add", "."]);
    repo.command(
        "git",
        &[
            "-c",
            "user.name=Pion",
            "-c",
            "user.email=pion@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Add CLI tests",
        ],
    );
    repo.write("target/calls.json", &data.to_string());
    repo.write("target/refs/input.json",&serde_json::json!({
        "package":"fixture",
        "definitions":[
            {"id":"fixture::decision","name":"decision","file":"app/src/lib.rs","callable":true,"first_line":1,"last_line":1},
            {"id":"fixture::direct","name":"direct","file":"app/src/lib.rs","callable":true,"first_line":2,"last_line":2,"test":"direct"},
            {"id":"fixture::main","name":"main","file":"app/src/main.rs","callable":true,"first_line":1,"last_line":4},
            {"id":"fixture::real_cli","name":"real_cli","file":"app/tests/launch.rs","callable":true,"first_line":5,"last_line":8,"test":"real_cli"}
        ],
        "mentions":[], "affects":[["fixture::decision","fixture::direct"]]
    }).to_string());
    repo.write(
        "app/src/lib.rs",
        "pub fn decision() -> bool { false }\n#[test] fn direct(){assert!(decision());}\n",
    );
    let indexed = ["--refs", "target/refs", "--refs-revision", "base"];
    let first = repo.plan(&indexed);
    assert_eq!(
        first["crates"]["fixture"]["selection"]["tests"],
        serde_json::json!(["direct"])
    );
    let args = [indexed.as_slice(), &["--trace", "target/calls.json"]].concat();
    let plan = repo.plan(&args);
    let cases = &plan["crates"]["fixture"];
    assert_eq!(
        cases["selection"]["tests"],
        serde_json::json!(["direct", "real_cli"]),
        "{plan}"
    );
    assert!(
        cases["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["reason"] == "observed"
                && r["via_command"] == true
                && r["test"] == "real_cli")
    );
    let stale = repo.plan(&["--refs", "target/refs", "--trace", "target/calls.json"]);
    assert_eq!(
        stale["trace"]["stale_files"],
        serde_json::json!(["app/src/lib.rs"])
    );
    assert_eq!(
        stale["crates"]["fixture"]["selection"]["tests"],
        serde_json::json!(["direct"])
    );
}

#[test]
fn non_compiling_mutation_and_failed_baseline_never_count_as_detections() {
    let repo = Repository::new();
    let source = r#"pub fn full_name() -> String { String::from("one") + "two" }
#[test]
fn names(){assert_eq!(full_name(),"onetwo");}"#;
    repo.write("app/src/lib.rs", source);
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_cargo-pion"))
            .current_dir(&repo.0)
            .args([
                "pion",
                "mutate",
                "--execute",
                "--format",
                "json",
                "app/src/lib.rs:1",
            ])
            .output()
            .unwrap()
    };
    let result = run();
    assert_eq!(
        result.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(data["mutations"][0]["outcome"], "build_error");
    assert!(
        data["mutations"][0]["failed_tests"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    repo.write("app/src/lib.rs", &source.replace("onetwo", "wrong"));
    let result = run();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("unmodified workspace"));
}

#[test]
fn build_file_moves_are_one_to_one_and_do_not_expand_selection_inputs() {
    use pion::checks::Manifest;
    let parse =
        |inputs: &str| Manifest::parse(&format!("[[checks]]\nid='page'\ninputs=[{inputs}]"));
    let moved = "{kind='build',path='new',renamed_from='old'}";
    let job = parse(moved).unwrap();
    assert_eq!(
        job.paths()
            .into_iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["new"]
    );
    for invalid in [
        "{kind='model',path='new',renamed_from='old'}",
        "{kind='build',path='./old',renamed_from='old'}",
        "{kind='build',path='new',renamed_from='../old'}",
    ] {
        assert!(parse(invalid).is_err(), "{invalid}");
    }
    for extra in [
        "{kind='build',path='other',renamed_from='./old'}",
        "{kind='build',path='./new',renamed_from='other'}",
        "{kind='build',path='other',renamed_from='new'}",
    ] {
        assert!(parse(&format!("{moved},{extra}")).is_err(), "{extra}");
    }
}
