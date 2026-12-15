//! Integration checks for workspace-relative reports and the opt-in CI check.

use std::fs;
use std::process::{Command, Output};

use camino::Utf8PathBuf;
use serde_json::{Value, json};

fn insights() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cargo-pion"));
    command.current_dir(env!("CARGO_MANIFEST_DIR")).args([
        "pion",
        "insights",
        "--manifest-path",
        "tests/fixtures/workspace/core/Cargo.toml",
    ]);
    command
}

fn report(output: Output, code: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("machine-readable report")
}

#[test]
fn text_review_limits_examples_and_keeps_test_and_scenario_evidence() {
    let result = insights()
        .args([
            "--refs",
            "tests/fixtures/records",
            "--scenarios",
            "tests/fixtures/workspace/api/tests/scenarios",
            "--limit",
            "1",
        ])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let text = String::from_utf8(result.stdout).unwrap();
    let nearest = text
        .split_once("Nearest checks for referenced functions")
        .unwrap()
        .1
        .split_once("Refactoring candidates")
        .unwrap()
        .0;
    assert_eq!(nearest.matches("direct dependents:").count(), 1);
    assert!(
        nearest.contains("test:") && nearest.contains("flow::sign_up_flow"),
        "{nearest}"
    );
    assert!(
        nearest.contains("scenario:") && nearest.contains("api/tests/scenarios/sign_up.yaml"),
        "{nearest}"
    );
    assert!(text.contains("auth/src/lib.rs:7 -> auth/src/repo.rs:1"));
}

#[test]
fn compiler_paths_end_at_a_test_descriptor_and_use_workspace_paths() {
    let output = insights()
        .args([
            "--refs",
            "tests/fixtures/records",
            "--scenarios",
            "tests/fixtures/workspace/api/tests/scenarios",
            "--format",
            "json",
            "--deny-cycles",
            "--limit",
            "1",
        ])
        .output()
        .unwrap();
    let review = report(output, 0);
    assert_eq!(review["cycles"], json!([]));
    assert_eq!(review["tests"], 9);
    assert_eq!(review["scenarios"], 2);
    assert_eq!(review["untraced_scenarios"], 0);
    assert!(review["history"].is_null());
    let nodes = review["symbols"].as_array().unwrap();
    let functions: Vec<_> = review["functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| &nodes[id.as_u64().unwrap() as usize])
        .collect();
    assert!(functions.iter().all(|s| s["test"].is_null()
        && !s["name"].as_str().unwrap().ends_with("#1")
        && s["name"] != "fx_core::main"));
    let mut step = *functions
        .iter()
        .find(|s| s["name"] == "fx_core::config::invalid_limit")
        .unwrap();
    assert_eq!(step["site"], json!({"path":"core/src/config.rs","line":21}));
    let mut hops = 0;
    while let Some(id) = step["next_test"].as_u64() {
        step = &nodes[id as usize];
        hops += 1;
        assert!(hops <= nodes.len());
    }
    assert_eq!(hops, 3);
    assert_eq!(
        step["test"],
        "fx-core::config::tests::a_limit_is_parsed_from_text"
    );
    let equality = functions
        .iter()
        .find(|s| s["name"] == "fx_tools::{impl#0}::eq")
        .unwrap();
    let body = &nodes[equality["next_test"].as_u64().unwrap() as usize];
    let descriptor = &nodes[body["next_test"].as_u64().unwrap() as usize];
    assert_eq!(descriptor["test"], "fx-tools::compares_sizes");
    assert!(
        functions
            .iter()
            .any(|s| s["scenario"] == "api/tests/scenarios/sign_in.yaml")
    );
}

#[test]
fn deny_cycles_reports_the_loop_and_skips_stale_or_unrelated_records() {
    let dir = Utf8PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("pion-insights-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let record = |package: &str, name: &str, file: &str, target: &str| {
        json!({
            "package": package,
            "definitions": [{"id":name,"name":name,"file":file,"first_line":1,"last_line":5,"callable":true}],
            "mentions": [{"file":file,"line":3,"column":2,"to":target,"callable":true}],
            "affects": [[target,name]]
        })
    };
    for (name, data) in [
        ("a", record("fx-core", "a", "core/src/token.rs", "b")),
        ("b", record("fx-auth", "b", "auth/src/repo.rs", "a")),
        ("c", record("unrelated", "c", "old.rs", "a")),
    ] {
        fs::write(dir.join(format!("{name}.json")), data.to_string()).unwrap();
    }
    let mut command = insights();
    command.arg("--refs").arg(&dir).args(["--format", "json"]);
    let review = report(command.output().unwrap(), 0);
    assert_eq!(review["files"].as_array().unwrap().len(), 2);
    assert_eq!(
        review["cycles"][0]["files"],
        json!(["auth/src/repo.rs", "core/src/token.rs"])
    );
    assert_eq!(review["cycles"][0]["example"][0]["reference"]["line"], 3);
    command.arg("--deny-cycles");
    assert_eq!(report(command.output().unwrap(), 2), review);
    fs::write(dir.join("b.failed"), "fx-auth\n").unwrap();
    let partial = report(command.output().unwrap(), 0);
    assert_eq!(partial["unrecorded"], json!(["fx-auth"]));
    assert_eq!(partial["cycles"], json!([]));
    let snapshot = dir.join("earlier.insights");
    fs::write(&snapshot, partial.to_string()).unwrap();
    fs::remove_file(dir.join("b.failed")).unwrap();
    let changed = || {
        let mut cmd = insights();
        cmd.arg("--refs")
            .arg(&dir)
            .arg("--snapshot")
            .arg(&snapshot)
            .args(["--format", "json", "--deny-new-cycles"]);
        cmd.output().unwrap()
    };
    let new = report(changed(), 2);
    let delta = &new["quality"]["timeline"][1]["delta"];
    assert_eq!(
        delta["added_cycles"],
        json!([["auth/src/repo.rs", "core/src/token.rs"]])
    );
    assert_eq!(delta["added_edges"].as_array().unwrap().len(), 2);
    fs::write(&snapshot, review.to_string()).unwrap();
    let stable = report(changed(), 0);
    assert_eq!(
        stable["quality"]["timeline"][1]["delta"]["added_cycles"],
        json!([])
    );
    assert_eq!(partial["files"].as_array().unwrap().len(), 1);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_or_missing_inputs_do_not_silently_return_an_empty_graph() {
    for flags in [
        &[][..],
        &["--refs", "dir", "--scip", "file"],
        &["--refs", "dir", "--history", "0"],
        &["--refs", "dir", "--history", "5001"],
    ] {
        let output = insights().args(flags).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn losing_the_last_test_path_can_fail_ci_even_when_the_function_moves() {
    let dir = Utf8PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("pion-lost-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = "core/src/token.rs";
    let save = |line: u32, linked: bool| {
        let record = json!({"package":"fx-core","definitions":[
            {"id":"fx_core::expired","name":"expired","file":path,"first_line":line,"last_line":line+1,"callable":true},
            {"id":"fx_core::checks","name":"checks","file":path,"first_line":17,"last_line":20,"callable":true,"test":"checks"}
        ],"mentions":[],"affects":if linked{json!([["fx_core::expired","fx_core::checks"]])}else{json!([])}});
        fs::write(dir.join("references.json"), record.to_string()).unwrap();
    };
    let run = || {
        let mut cmd = insights();
        cmd.arg("--refs").arg(&dir).args(["--format", "json"]);
        cmd
    };
    save(7, true);
    let before = report(run().output().unwrap(), 0);
    assert_eq!(before["quality"]["timeline"][0]["with_test"], 1);
    let snapshot = dir.join("before.insights");
    fs::write(&snapshot, before.to_string()).unwrap();
    save(8, false);
    let after = report(
        run()
            .arg("--snapshot")
            .arg(&snapshot)
            .arg("--deny-lost-tests")
            .output()
            .unwrap(),
        2,
    );
    assert_eq!(
        after["quality"]["timeline"][1]["delta"]["lost_tests"],
        json!([{"name":"fx_core::expired","path":path,"line":8}])
    );
    fs::remove_dir_all(dir).unwrap();
}
