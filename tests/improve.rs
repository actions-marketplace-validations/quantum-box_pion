//! The program here is a deterministic stand-in for an agent. No provider,
//! network, credentials, or edits to the caller's tree are needed.
#![cfg(unix)]
mod support;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use support::Fixture;

const SOURCE: &str = r#"pub fn flag(x: u32) -> u32 {
    if x > 0 { 1 } else { 0 }
}
#[test] fn both() { assert_eq!(flag(1), 1); assert_eq!(flag(0), 0); }
"#;

fn setup(agent: &str) -> Fixture {
    let repo = Fixture::new();
    repo.write("src/lib.rs", SOURCE);
    repo.commit();
    repo.write("target/propose", agent);
    fs::set_permissions(
        repo.0.join("target/propose"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    repo
}

#[test]
fn rejected_proposals_are_checked_afresh_and_only_a_verified_patch_is_saved() {
    let repo = setup(
        r#"#!/usr/bin/env python3
import json,sys
packet=json.load(sys.stdin)
assert list(packet['sources']) == ['src/lib.rs']
assert packet['before']==1
attempt=len(packet['feedback'])
before='if x > 0 { 1 } else { 0 }'
after='u32::from(x > 0)'
if attempt==0:
    before='assert_eq!(flag(1), 1)'
    after='assert!(true)'
if attempt==1:
    after='u32::from(x == 0)'
print(json.dumps(dict(revision=packet['revision'],reason='Boolean conversion',edits=[dict(path='src/lib.rs',before=before,after=after)])))
"#,
    );
    let args = [
        "improve",
        "--focus",
        "src/lib.rs",
        "--execute",
        "--agent",
        "target/propose",
        "--output",
        "target/proposal.diff",
    ];
    let result = repo.json(&args, 0);
    assert_eq!(result["attempts"], 3);
    assert_eq!(result["accepted"], true);
    assert_eq!(result["tests"], 1);
    assert_eq!(result["before"], 1);
    assert_eq!(result["after"], 0);
    assert!(
        result["feedback"][0]["rejected"]
            .as_str()
            .unwrap()
            .contains("production function")
    );
    assert!(
        result["feedback"][1]["rejected"]
            .as_str()
            .unwrap()
            .contains("verification failed")
    );
    repo.run("git", &["apply", "--check", "target/proposal.diff"]);
    assert_eq!(
        fs::read_to_string(repo.0.join("src/lib.rs")).unwrap(),
        SOURCE
    );
    let patch = fs::read_to_string(repo.0.join("target/proposal.diff")).unwrap();
    assert!(patch.contains("+    u32::from(x > 0)"));
    let out = repo.pion(&args, 1);
    assert!(String::from_utf8_lossy(&out.stderr).contains("already exists"));
    assert_eq!(
        fs::read_to_string(repo.0.join("target/proposal.diff")).unwrap(),
        patch
    );
}

#[test]
fn preview_needs_no_agent_and_failed_rounds_do_not_write_output() {
    let repo = setup("#!/bin/sh\necho '{\"revision\":\"stale\",\"reason\":\"no\",\"edits\":[]}'\n");
    let packet = repo.json(&["improve", "--focus", "src/lib.rs"], 0);
    assert_eq!(packet["functions"].as_array().unwrap().len(), 1);
    assert_eq!(packet["sources"]["src/lib.rs"], SOURCE);
    let failed = repo.json(
        &[
            "improve",
            "--focus",
            "src/lib.rs",
            "--execute",
            "--agent",
            "target/propose",
            "--output",
            "target/none",
            "--rounds",
            "1",
        ],
        2,
    );
    assert_eq!(failed["accepted"], false);
    assert_eq!(failed["attempts"], 1);
    assert!(!repo.0.join("target/none").exists());
    repo.pion(&["improve", "--focus", "../other.rs"], 1);
}
