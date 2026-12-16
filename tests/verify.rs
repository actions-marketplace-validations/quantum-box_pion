//! Real Cargo runs. The missing integration edge is intentional: the full
//! audit must find the regression even when the narrowed suite passes.
mod support;

use serde_json::{Value, json};
use support::Fixture;

fn source(n: u32) -> String {
    format!("pub fn value()->u32 {{\n    {n}\n}}\n#[test]\nfn positive(){{assert!(value()>0);}}\n")
}

fn setup(name: &str) -> Fixture {
    let repo = Fixture::new();
    repo.write("src/lib.rs", &source(1));
    repo.write(
        "tests/other.rs",
        "#[test] fn same() {assert_eq!(sample::value(),1);}\n",
    );
    repo.write(
        "checks.toml",
        r#"
[[checks]]
id="proof"
inputs=[{kind="implementation",path="src/lib.rs"}]
"#,
    );
    repo.commit();
    repo.write("src/lib.rs", &source(2));
    let record = json!({"package":"sample","definitions":[
        {"id":"sample::value","name":"value","callable":true,"file":"src/lib.rs","first_line":1,"last_line":3},
        {"id":format!("sample::{name}"),"test":name,"name":name,"callable":true,"file":"src/lib.rs","first_line":4,"last_line":5}
    ],"mentions":[],"affects":[["sample::value",format!("sample::{name}")]]});
    repo.write("target/references/input.json", &record.to_string());
    repo
}

fn verify(repo: &Fixture, extra: &[&str], code: i32) -> Value {
    let mut args = vec![
        "verify",
        "--base",
        "HEAD",
        "--refs",
        "target/references",
        "--format",
        "json",
    ];
    args.extend(extra);
    repo.json(&args, code)
}

#[test]
fn narrows_the_cargo_target_and_checks_it_against_full_execution() {
    let repo = setup("positive");
    let p = verify(&repo, &[], 0);
    assert_eq!(verify(&repo, &[], 0), p);
    assert!(p["execution"].is_null());
    assert_eq!(p["build_packages"], json!(["sample"]));
    let jobs = p["jobs"].as_array().unwrap();
    assert_eq!(jobs[0]["kind"], "check");
    assert_eq!(jobs[1]["kind"], "test");
    assert_eq!(jobs[1]["expected"], json!(["positive"]));
    assert!(
        jobs[1]["arguments"]
            .as_array()
            .unwrap()
            .contains(&json!("--lib"))
    );
    assert_eq!(jobs[2]["kind"], "clippy");
    let r = verify(&repo, &["--execute", "--audit-full"], 2);
    let execution = &r["execution"];
    assert_eq!(execution["jobs"][1]["status"], "passed", "{execution}");
    assert_eq!(execution["jobs"][1]["tests"], json!(["sample::positive"]));
    assert_eq!(execution["audit"]["missed"], json!(["other::same"]));
    assert_eq!(execution["audit"]["observed"], 2);
    assert_eq!(execution["passed"], false);
    assert!(execution["first_failure_ms"].is_number());
}

#[test]
fn reuse_is_opt_in_bound_to_inputs_and_never_marks_unrun_proofs_as_passed() {
    let repo = setup("positive");
    let flags = [
        "--execute",
        "--reuse-dir",
        "target/passes",
        "--context",
        "config-a",
    ];
    let first = verify(&repo, &flags, 0);
    assert_eq!(first["execution"]["reused"], 0);
    let warm = verify(&repo, &flags, 0);
    assert_eq!(warm["execution"]["reused"], 3);
    let mut other = flags;
    other[4] = "config-b";
    assert_eq!(verify(&repo, &other, 0)["execution"]["reused"], 0);
    repo.write("src/lib.rs", &source(3));
    assert_eq!(verify(&repo, &flags, 0)["execution"]["reused"], 0);
    let pending = verify(&repo, &["--execute", "--checks", "checks.toml"], 2);
    assert_eq!(pending["execution"]["jobs"][3]["status"], "pending");
    assert_eq!(pending["jobs"][3]["arguments"], json!(["check", "proof"]));
}

#[cfg(unix)]
#[test]
fn external_checks_pass_exact_arguments_and_always_run_again() {
    let repo = setup("positive");
    repo.write(
        "target/runner",
        r#"#!/bin/sh
set -eu
test "$#" = 2
test "$1" = check
test "$2" = proof
echo checked >>target/executions
"#,
    );
    repo.run("chmod", &["+x", "target/runner"]);
    let flags = [
        "--execute",
        "--stage",
        "external",
        "--checks",
        "checks.toml",
        "--runner",
        "target/runner",
        "--reuse-dir",
        "target/passes",
        "--context",
        "external",
    ];
    for _ in 0..2 {
        let done = verify(&repo, &flags, 0);
        assert_eq!(done["execution"]["jobs"][0]["status"], "passed");
        assert_eq!(done["execution"]["reused"], 0);
        assert_eq!(done["execution"]["complete"], false);
    }
    assert_eq!(
        std::fs::read_to_string(repo.0.join("target/executions")).unwrap(),
        "checked\nchecked\n"
    );
}

#[test]
fn a_scheduled_test_command_with_no_outcomes_is_inconclusive() {
    let repo = Fixture::new();
    repo.write("src/lib.rs", "pub fn value()->u32{2}\n");
    let done = repo.json(
        &[
            "verify",
            "--base",
            "HEAD",
            "--stage",
            "test",
            "--execute",
            "--audit-full",
            "--format",
            "json",
        ],
        2,
    );
    let execution = &done["execution"];
    assert_eq!(execution["jobs"][0]["status"], "inconclusive", "{done}");
    assert_eq!(execution["jobs"][0]["fallback"], false);
    assert_eq!(execution["jobs"][1]["status"], "inconclusive");
    assert_eq!(execution["audit"]["observed"], 0);
    assert_eq!(execution["passed"], false);
    assert_eq!(execution["complete"], false);
}

#[test]
fn stale_test_name_cannot_pass_silently() {
    let repo = setup("missing");
    repo.write(
        "tests/other.rs",
        "#[test] fn same() {assert!(sample::value()>0);}\n",
    );
    repo.run("git", &["add", "tests/other.rs"]);
    repo.run(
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
            "Passing control",
        ],
    );
    let r = verify(&repo, &["--execute", "--fail-fast"], 2);
    let results = &r["execution"]["jobs"];
    assert_eq!(results[1]["status"], "inconclusive", "{r}");
    assert_eq!(results[1]["fallback"], true);
    assert_eq!(results[2]["status"], "skipped");
}

#[test]
fn incremental_stages_report_deferred_work_and_a_bad_audit_revokes_receipts() {
    let repo = setup("positive");
    let flags = [
        "--execute",
        "--reuse-dir",
        "target/passes",
        "--context",
        "fixture",
    ];
    let mut one = flags.to_vec();
    one.extend(["--stage", "test"]);
    let test = verify(&repo, &one, 0);
    assert_eq!(test["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(test["jobs"][0]["kind"], "test");
    assert_eq!(test["deferred"].as_array().unwrap().len(), 2);
    assert_eq!(test["execution"]["passed"], true);
    assert_eq!(test["execution"]["complete"], false);
    let all = verify(&repo, &flags, 0);
    assert_eq!(all["execution"]["reused"], 1);
    assert_eq!(all["execution"]["complete"], true);
    let mut audit = flags.to_vec();
    audit.push("--audit-full");
    let failed = verify(&repo, &audit, 2);
    assert_eq!(failed["execution"]["reused"], 3);
    assert_eq!(
        failed["execution"]["audit"]["missed"],
        json!(["other::same"])
    );
    let next = verify(&repo, &one, 2);
    assert_eq!(next["execution"]["reused"], 0);
    assert_eq!(next["execution"]["audit_required"], true);
    let invalid = repo.pion(
        &[
            "verify",
            "--base",
            "HEAD",
            "--stage",
            "check",
            "--execute",
            "--audit-full",
        ],
        1,
    );
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("requires the test stage"));
}

#[cfg(unix)]
#[test]
fn index_reuse_checks_source_context_tool_version_and_artifact_integrity() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    let repo = Fixture::new();
    let path = repo.0.join("target/bin/rust-analyzer");
    repo.write(
        "target/bin/rust-analyzer",
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "$TEST_TOOL_VERSION"; exit 0; fi
set -eu
[ "$1" = "scip" ]
[ "$3" = "--output" ]
echo index >> target/builds
cp src/lib.rs "$4"
echo diagnostic >&2
"#,
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let run = |context: &str, version: &str, builds: usize| {
        let out = repo
            .cmd(env!("CARGO_BIN_EXE_cargo-pion"))
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    path.parent().unwrap().display(),
                    std::env::var("PATH").unwrap()
                ),
            )
            .env("TEST_TOOL_VERSION", version)
            .args([
                "pion",
                "index",
                "--output",
                "target/sample.scip",
                "--reuse-dir",
                "target/cache",
                "--context",
                context,
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            fs::read_to_string(repo.0.join("target/builds"))
                .unwrap()
                .lines()
                .count(),
            builds
        );
        assert_eq!(
            fs::read_to_string(repo.0.join("target/sample.scip.log")).unwrap(),
            "diagnostic\n"
        );
        assert_eq!(
            fs::read(repo.0.join("target/sample.scip")).unwrap(),
            fs::read(repo.0.join("src/lib.rs")).unwrap()
        );
    };
    run("x", "a", 1);
    repo.write("target/sample.scip", "overwritten");
    repo.write("target/sample.scip.log", "overwritten");
    run("x", "a", 1);
    let dir = fs::read_dir(repo.0.join("target/cache"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let scip = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|d| d.path())
        .find(|p| p.extension().is_some_and(|e| e == "scip"))
        .unwrap();
    fs::write(scip, "damaged").unwrap();
    run("x", "a", 2);
    run("x", "b", 3);
    repo.write("src/lib.rs", &source(8));
    run("x", "b", 4);
    run("y", "b", 5);
}

fn integration(extra_manifest: &str) -> Fixture {
    let repo = Fixture::new();
    repo.write("src/lib.rs", &source(1));
    repo.write(
        "tests/other.rs",
        "#[test] fn same() {assert!(sample::value()>0);}\n",
    );
    if !extra_manifest.is_empty() {
        let original = std::fs::read_to_string(repo.0.join("Cargo.toml")).unwrap();
        repo.write("Cargo.toml", &format!("{original}\n{extra_manifest}"));
    }
    repo.commit();
    repo.write("src/lib.rs", &source(2));
    let record = json!({"package":"sample","definitions":[
        {"id":"sample::value","name":"value","callable":true,"file":"src/lib.rs","first_line":1,"last_line":3},
        {"id":"sample::same","test":"same","name":"same","callable":true,"file":"tests/other.rs","first_line":1,"last_line":1}
    ],"mentions":[],"affects":[["sample::value","sample::same"]]});
    repo.write("target/references/input.json", &record.to_string());
    repo
}

#[test]
fn unique_integration_root_only_builds_its_test_target() {
    let repo = integration("");
    let r = verify(&repo, &["--execute", "--stage", "test", "--audit-full"], 0);
    let args = r["jobs"][0]["arguments"].as_array().unwrap();
    assert!(
        args.windows(2).any(|pair| pair == ["--test", "other"]),
        "{r}"
    );
    let execution = &r["execution"];
    assert_eq!(execution["jobs"][0]["tests"], json!(["other::same"]));
    assert_eq!(execution["audit"]["observed"], 2);
    assert_eq!(execution["complete"], false);
}

#[test]
fn feature_gated_and_ambiguous_targets_keep_cargos_full_target_set() {
    for manifest in [
        "[features]\nextra=[]\n[[test]]\nname='other'\npath='tests/other.rs'\nrequired-features=['extra']",
        "[[test]]\nname='other'\npath='tests/other.rs'\n[[test]]\nname='other_two'\npath='tests/other.rs'",
    ] {
        let repo = integration(manifest);
        let r = verify(&repo, &["--stage", "test"], 0);
        let args = r["jobs"][0]["arguments"].as_array().unwrap();
        assert!(!args.contains(&json!("--test")), "{r}");
        assert_eq!(r["jobs"][0]["expected"], json!(["same"]));
    }
}

#[test]
fn an_uncovered_input_requests_full_tests_and_keeps_the_gap_visible() {
    let repo = Fixture::new();
    repo.write(
        "Cargo.toml",
        "[workspace]\nmembers=['child']\nresolver='3'\n",
    );
    repo.write(
        "child/Cargo.toml",
        "[package]\nname='member'\nversion='0.1.0'\nedition='2024'\n",
    );
    repo.write("child/src/lib.rs", &source(1));
    repo.run("cargo", &["generate-lockfile", "--offline"]);
    repo.commit();
    repo.write("outside/guide.md", "untracked input\n");
    let r = repo.json(
        &[
            "verify",
            "--base",
            "HEAD",
            "--execute",
            "--stage",
            "test",
            "--format",
            "json",
        ],
        2,
    );
    assert_eq!(r["plan"]["uncovered"], json!(["outside/guide.md"]));
    assert_eq!(r["workspace_fallback"], true, "{r}");
    assert!(
        r["jobs"][0]["arguments"]
            .as_array()
            .unwrap()
            .contains(&json!("--workspace"))
    );
    assert_eq!(
        r["execution"]["jobs"][0]["tests"].as_array().unwrap().len(),
        1
    );
    assert_eq!(r["execution"]["passed"], false);
}

fn two_libraries() -> Fixture {
    let repo = Fixture::new();
    repo.write(
        "Cargo.toml",
        "[workspace]\nmembers=['one','two']\nresolver='3'\n",
    );
    for name in ["one", "two"] {
        repo.write(
            &format!("{name}/Cargo.toml"),
            &format!("[package]\nname='{name}'\nversion='0.1.0'\nedition='2024'\n"),
        );
        repo.write(&format!("{name}/src/lib.rs"), "mod math;\n");
        repo.write(&format!("{name}/src/math.rs"), &source(1));
    }
    repo.run("cargo", &["generate-lockfile", "--offline"]);
    repo.commit();
    for name in ["one", "two"] {
        let file = format!("{name}/src/math.rs");
        repo.write(&file, &source(2));
        let from = format!("{name}::math::value");
        let to = format!("{name}::math::positive");
        let record = json!({"package":name,"definitions":[
           {"id":from,"name":"value","callable":true,"file":file,"first_line":1,"last_line":3},
           {"id":to,"test":"math::positive","name":"positive","callable":true,"file":file,"first_line":4,"last_line":5}
        ],"mentions":[],"affects":[[from,to]]});
        repo.write(
            &format!("target/references/{name}.json"),
            &record.to_string(),
        );
    }
    repo
}

#[test]
fn batched_library_checks_need_a_witness_in_each_binary_even_for_equal_names() {
    let repo = two_libraries();
    let stage = ["--stage", "test", "--execute"];
    let r = verify(&repo, &stage, 0);
    assert_eq!(r["jobs"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(r["jobs"][0]["expected"], json!(["math::positive"]));
    let names = json!(["one::math::positive", "two::math::positive"]);
    assert_eq!(r["jobs"][0]["witnesses"], names);
    assert_eq!(r["execution"]["jobs"][0]["tests"], names);

    // A stale second test with the same unqualified name must never pass.
    // Only a package-internal body change is visible to the selector.
    repo.write(
        "two/src/math.rs",
        &source(1).replace("positive", "different"),
    );
    repo.write("one/src/math.rs", &source(1));
    repo.commit();
    repo.write(
        "two/src/math.rs",
        &source(2).replace("positive", "different"),
    );
    repo.write("one/src/math.rs", &source(2));
    let stale = verify(&repo, &stage, 2);
    let job = &stale["execution"]["jobs"][0];
    assert_eq!(job["status"], "inconclusive");
    assert_eq!(job["fallback"], true);
    let split = verify(&repo, &["--stage", "test", "--execute", "--fail-fast"], 2);
    assert_eq!(split["jobs"].as_array().unwrap().len(), 2);
}

#[test]
fn a_same_named_library_test_cannot_mask_a_missing_integration_test() {
    let repo = integration("");
    repo.write("src/lib.rs", &source(1).replace("positive", "same"));
    repo.write("tests/other.rs", "#[test] fn different() {}\n");
    repo.commit();
    repo.write("src/lib.rs", &source(2).replace("positive", "same"));
    let result = verify(&repo, &["--execute", "--stage", "test"], 2);
    assert_eq!(result["jobs"][0]["witnesses"], json!(["other::same"]));
    let job = &result["execution"]["jobs"][0];
    assert_eq!(job["fallback"], true);
    assert_eq!(job["status"], "inconclusive");
    assert_eq!(job["tests"], json!(["other::different", "sample::same"]));
}

#[test]
fn integration_binary_names_match_cargo_even_with_a_hyphen() {
    let repo = integration("[[test]]\nname='other-tests'\npath='tests/other.rs'");
    let result = verify(&repo, &["--execute", "--stage", "test"], 0);
    let job = &result["execution"]["jobs"][0];
    assert_eq!(job["fallback"], false);
    assert_eq!(job["tests"], json!(["other_tests::same"]));
    assert_eq!(result["jobs"][0]["witnesses"], job["tests"]);
}

#[test]
fn priority_only_reorders_existing_test_jobs_and_preserves_audits_and_passes() {
    let repo = two_libraries();
    // The first test reaches the change indirectly. The second references
    // it directly. Both packages have the same test name.
    let path = "one/src/math.rs";
    let body = |n| source(n).replace("value()>0", "helper()>0") + "fn helper()->u32 {value()}\n";
    repo.write(path, &body(1));
    repo.write("two/src/math.rs", &source(1));
    repo.commit();
    repo.write(path, &body(2));
    repo.write("two/src/math.rs", &source(2));
    let record = json!({"package":"one","definitions":[
        {"id":"one::math::value","name":"value","callable":true,"file":path,"first_line":1,"last_line":3},
        {"id":"one::math::positive","test":"math::positive","name":"positive","callable":true,"file":path,"first_line":4,"last_line":5},
        {"id":"one::math::helper","name":"helper","callable":true,"file":path,"first_line":6,"last_line":6}
    ],"mentions":[],"affects":[["one::math::value","one::math::helper"],["one::math::helper","one::math::positive"]]});
    repo.write("target/references/one.json", &record.to_string());

    let normal = verify(&repo, &[], 0);
    let together = verify(&repo, &["--prioritize-similar"], 0);
    assert_eq!(normal["plan"], together["plan"]);
    assert_eq!(together["jobs"].as_array().unwrap().len(), 3);
    assert_eq!(
        together["jobs"][1]["priority"]["package"], "two",
        "{together}"
    );
    assert_eq!(
        together["jobs"][1]["witnesses"],
        normal["jobs"][1]["witnesses"]
    );
    assert_eq!(normal["jobs"][0], together["jobs"][0]);
    assert_eq!(normal["jobs"][2], together["jobs"][2]);

    let args = [
        "--execute",
        "--fail-fast",
        "--stage",
        "test",
        "--reuse-dir",
        "target/passes",
        "--context",
        "order",
    ];
    let old = verify(&repo, &args, 0);
    let new = verify(
        &repo,
        &[&args[..], &["--prioritize-similar", "--audit-full"]].concat(),
        0,
    );
    assert_eq!(old["plan"], new["plan"]);
    assert_eq!(old["jobs"][0]["witnesses"], json!(["one::math::positive"]));
    assert_eq!(new["jobs"][0]["priority"]["package"], "two");
    assert_eq!(new["jobs"][1]["priority"]["cosine"], 0.0);
    for i in 0..2 {
        let mut job = new["jobs"][i].clone();
        assert!(job.as_object_mut().unwrap().remove("priority").is_some());
        assert_eq!(job, old["jobs"][1 - i]);
    }
    assert_eq!(new["execution"]["reused"], 2, "{new}");
    assert_eq!(new["jobs"][2]["kind"], "audit");
    assert_eq!(new["execution"]["audit"]["observed"], 2);

    let err = repo.pion(&["verify", "--base", "HEAD", "--prioritize-similar"], 1);
    assert!(String::from_utf8_lossy(&err.stderr).contains("requires --scip or --refs"));
}
