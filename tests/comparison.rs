//! A baseline must be read from Git even if the user already edited the code.
mod support;
use serde_json::Value;
use std::{fs, path::PathBuf};
use support::Fixture;

#[test]
fn git_review_reconstructs_the_old_tree_and_retains_reports_on_a_regression() {
    let repo = Fixture::new();
    repo.write(
        "src/lib.rs",
        "pub fn value()->u32{1}\n#[test]\nfn evidence(){assert_eq!(value(),1);}\n",
    );
    // Both revisions have the same Cargo package identity. A build script
    // shows which output directory rust-analyzer actually uses for each.
    repo.write(
        "build.rs",
        r#"fn main() {
    println!("cargo::rerun-if-changed=src/lib.rs");
    if let Some(dir) = std::env::var_os("PION_TEST_OUTPUTS") {
        let text = std::fs::read_to_string("src/lib.rs").unwrap();
        let name = if text.contains("fn evidence(") { "base" } else { "current" };
        let record = std::path::PathBuf::from(dir).join(name);
        std::fs::write(record, std::env::var("OUT_DIR").unwrap()).unwrap();
    }
}
"#,
    );
    repo.commit();
    let head = repo
        .cmd("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap()
        .stdout;
    let new = "pub fn value()->u32{2}\nstruct S { number:u32 }\nfn read(s:S)->u32 { let _ = \"品番\"; s.number }\n";
    repo.write("src/lib.rs", new);
    let records = repo.0.join("target/observed");
    fs::create_dir_all(&records).unwrap();
    let shared = repo.0.join("target/shared");
    let output = repo
        .cmd(env!("CARGO_BIN_EXE_cargo-pion"))
        .args(["pion", "review", "--base", "HEAD", "--deny-regressions"])
        .env("CARGO_TARGET_DIR", &shared)
        .env("CARGO_BUILD_BUILD_DIR", &shared)
        .env("PION_TEST_OUTPUTS", &records)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let artifacts = |name: &str| PathBuf::from(fs::read_to_string(records.join(name)).unwrap());
    assert!(!artifacts("base").starts_with(&shared));
    assert!(artifacts("current").starts_with(&shared));
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 lost test paths"));
    let dir = repo.0.join("target/pion/review");
    let read = |name: &str| -> Value {
        serde_json::from_slice(&fs::read(dir.join(name)).unwrap()).unwrap()
    };
    let before = read("before.json");
    assert_eq!(
        before["quality"]["label"],
        String::from_utf8_lossy(&head).trim()
    );
    let report = read("insights.json");
    let design = &report["quality"]["design"];
    assert_eq!(design["unresolved"], serde_json::json!([]));
    assert_eq!(design["resources"][0]["uses"][0]["mode"], "read");
    let delta = &report["quality"]["timeline"][1]["delta"];
    assert_eq!(delta["lost_tests"].as_array().unwrap().len(), 1);
    let schedule = read("verify.json");
    assert_eq!(schedule["plan"], read("plan.json"));
    assert!(schedule["execution"].is_null());
    assert!(
        fs::read_to_string(dir.join("space.html"))
            .unwrap()
            .contains("設計レビュー")
    );
    let second = repo.pion(
        &[
            "review",
            "--base-scip",
            "target/pion/review/base.scip",
            "--scip",
            "target/pion/review/index.scip",
            "--json-only",
            "--output",
            "target/replay",
        ],
        0,
    );
    assert!(!String::from_utf8_lossy(&second.stdout).contains("Indexing"));
    assert!(!repo.0.join("target/replay/space.html").exists());
    assert_eq!(
        fs::read(dir.join("insights.json")).unwrap(),
        fs::read(repo.0.join("target/replay/insights.json")).unwrap()
    );
    assert_eq!(fs::read_to_string(repo.0.join("src/lib.rs")).unwrap(), new);
    assert_eq!(
        repo.cmd("git")
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
        head
    );
    assert!(
        repo.cmd("git")
            .args(["diff", "--cached", "--quiet"])
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn git_review_rejects_a_missing_base_before_generating_a_plan() {
    let repo = Fixture::new();
    let failure = repo.pion(&["review", "--base", "missing/revision"], 1);
    assert!(!failure.stderr.is_empty());
    assert!(!repo.0.join("target/pion/review/verify.json").exists());
    let preview = repo.json(&["verify", "--base", "HEAD", "--format", "json"], 0);
    assert!(preview["execution"].is_null());
}
