//! Shape, graph and evidence are joined without changing the test planner.
mod support;

use serde_json::{Value, json};
use support::Fixture;

fn item(name: &str, path: &str, line: u32) -> Value {
    json!({"name":name,"id":format!("sample::{name}"),"file":path,"first_line":line,"last_line":line,"callable":true})
}

fn review(repo: &Fixture, more: &[&str], code: i32) -> Value {
    let mut args = vec!["insights", "--refs", "target/records", "--format", "json"];
    args.extend_from_slice(more);
    repo.json(&args, code)
}

fn set_functions(repo: &Fixture, file: &str, names: &[&str], body: &str, reached: bool) {
    let mut definitions = vec![];
    let mut src = String::new();
    for (i, &name) in names.iter().enumerate() {
        src.push_str(&format!("pub fn {name}(x:u32)->u32{{{body}}}\n"));
        definitions.push(item(name, file, i as u32 + 1));
    }
    let mut test = item("roundtrip", file, names.len() as u32 + 1);
    test["test"] = json!("roundtrip");
    definitions.push(test);
    src.push_str("#[test]fn roundtrip(){}\n");
    repo.write(file, &src);
    let affects = if reached {
        json!([[format!("sample::{}", names[0]), "sample::roundtrip"]])
    } else {
        json!([])
    };
    repo.write(
        "target/records/one.json",
        &json!({"package":"sample","definitions":definitions,"mentions":[],"affects":affects})
            .to_string(),
    );
}

#[test]
fn moving_and_renaming_preserves_the_comparison_and_does_not_hide_a_lost_test() {
    let repo = Fixture::new();
    set_functions(&repo, "src/lib.rs", &["original"], "x + 1", true);
    let before = review(&repo, &[], 0);
    repo.write("target/base.json", &before.to_string());
    let compare = ["--snapshot", "target/base.json", "--deny-regressions"];
    set_functions(
        &repo,
        "src/sub.rs",
        &["renamed"],
        " x+1 /* comment */ ",
        false,
    );
    let current = review(&repo, &compare, 2);
    let d = &current["quality"]["timeline"][1]["delta"];
    assert_eq!(d["moved"][0]["from"]["name"], "sample::original");
    assert_eq!(d["moved"][0]["to"]["path"], "src/sub.rs");
    assert_eq!(d["lost_tests"][0]["name"], "sample::renamed");
    assert_eq!(d["compared"], 1);
    assert_eq!(d["profiles_compared"], 1);
    assert_eq!(d["comparable"], true);
    set_functions(&repo, "src/sub.rs", &["renamed", "also"], "x+1", false);
    // No false loss or invented move. With no remaining source-backed
    // pair the check cannot assert that design quality was maintained.
    let ambiguous = review(&repo, &compare, 2);
    let d = &ambiguous["quality"]["timeline"][1]["delta"];
    let preview = review(&repo, &compare[..2], 0);
    assert_eq!(d, &preview["quality"]["timeline"][1]["delta"]);
    assert_eq!(d["lost_tests"], json!([]));
    assert_eq!(d["profiles_compared"], 0);
    assert_eq!(d["comparable"], false);
    assert_eq!(d["compared"], 0);
    assert_eq!(d["moved"], json!([]));
    assert_eq!(d["unmatched_before"], 1);
    assert_eq!(d["unmatched_after"], 2);
}

#[test]
fn same_spelling_different_field_and_reviewed_override() {
    let repo = Fixture::new();
    let lines = [
        "struct Order { id:u32 }",
        "struct User { id:u32 }",
        r#"fn order_id(x:Order)->u32{let _="品番";x.id}"#,
        "fn update_order(x:&mut Order){x.id += 1;}",
        "fn user_id(y:User)->u32{y.id}",
        "fn unknown(x:Unknown)->u32{x.id}",
    ];
    let path = "src/lib.rs";
    repo.write(path, &lines.join("\n"));
    let mut defs = vec![];
    for (i, name) in ["Order::id", "User::id"].iter().enumerate() {
        defs.push(json!({"id":format!("sample::{name}"),"name":"id","file":path,"first_line":i+1,"last_line":i+1,"callable":false}));
    }
    let mut mentions = vec![];
    let mut affects = vec![];
    for (i, name) in ["order_id", "update_order", "user_id", "unknown"]
        .iter()
        .enumerate()
    {
        defs.push(item(name, path, i as u32 + 3));
        if i == 3 {
            continue;
        }
        let to = if i == 2 {
            "sample::User::id"
        } else {
            "sample::Order::id"
        };
        mentions.push(json!({"file":path,"line":i+3,"column":lines[i+2].split_once(".id").unwrap().0.chars().count()+1,"to":to,"callable":false}));
        affects.push(json!([to, format!("sample::{name}")]));
    }
    repo.write(
        "target/records/one.json",
        &json!({"package":"sample","definitions":defs,"mentions":mentions,"affects":affects})
            .to_string(),
    );
    let current = review(&repo, &[], 0);
    let design = &current["quality"]["design"];
    assert_eq!(design["resources"].as_array().unwrap().len(), 2);
    assert_eq!(design["resources"][0]["uses"][1]["mode"], "update");
    assert_eq!(design["groups"][0]["origin"], "data");
    assert_eq!(design["groups"][0]["members"].as_array().unwrap().len(), 2);
    assert_eq!(design["unresolved"][0]["member"], "id");
    assert_eq!(
        design["modules"][0]["components"].as_array().unwrap().len(),
        3
    );
    assert_eq!(design["modules"][0]["cohesion_percent"], 16);
    let distance = |other: &str| {
        review(
            &repo,
            &[
                "--near",
                "sample::order_id",
                "--against",
                other,
                "--axis",
                "data",
            ],
            0,
        )["neighbors"][0]["distance"]
            .clone()
    };
    assert_eq!(distance("sample::update_order"), 0.0);
    assert_eq!(distance("sample::user_id"), 1.0);
    assert!(distance("sample::unknown").is_null());
    let id = design["profiles"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let mut suggestions = json!({"revision":design["revision"],"groups":[{"id":"orders","label":"Unconfirmed","reason":"test","members":[id]}]});
    repo.write("target/agent.json", &suggestions.to_string());
    let flags = [
        "--suggestions",
        "target/agent.json",
        "--responsibilities",
        "target/review.toml",
    ];
    repo.write("target/review.toml",r#"
[[groups]]
id="model:orders"
label="注文"
reason="Order の状態だけを扱う"
members=[{path="src/lib.rs",symbol="sample::order_id"},{path="src/lib.rs",symbol="sample::update_order"}]
[[groups]]
id="word:order"
label="名前だけ"
reason="名前だけでは判断しない"
reject=true
"#);
    let reviewed = review(&repo, &flags, 0);
    let groups = &reviewed["quality"]["design"]["groups"];
    assert_eq!(groups[0]["origin"], "reviewed");
    assert_eq!(groups[0]["members"].as_array().unwrap().len(), 2);
    assert_eq!(groups[1]["rejected"], true);
    assert_eq!(
        reviewed["quality"]["design"]["revision"],
        design["revision"]
    );
    suggestions["revision"] = json!("old");
    repo.write("target/agent.json", &suggestions.to_string());
    repo.pion(
        &[
            "insights",
            "--refs",
            "target/records",
            "--suggestions",
            "target/agent.json",
        ],
        1,
    );
}

#[test]
fn duplicate_bodies_are_review_items_and_complexity_regressions_can_block_ci() {
    let repo = Fixture::new();
    let body = "let remaining = x.saturating_sub(1); remaining.saturating_add(2)";
    set_functions(
        &repo,
        "src/lib.rs",
        &["discount_order", "discount_estimate"],
        body,
        false,
    );
    let baseline = review(&repo, &[], 0);
    let d = &baseline["quality"]["design"];
    assert_eq!(d["totals"]["shared_bodies"], 1);
    assert_eq!(d["groups"][0]["origin"], "body");
    assert_eq!(d["groups"][1]["label"], "discount");
    repo.write("target/base.json", &baseline.to_string());
    set_functions(
        &repo,
        "src/lib.rs",
        &["discount_order", "discount_estimate"],
        &format!("{} x", "if x>5 {return 5;} ".repeat(9)),
        false,
    );
    let after = review(
        &repo,
        &["--snapshot", "target/base.json", "--deny-regressions"],
        2,
    );
    let d = &after["quality"]["timeline"][1]["delta"];
    assert_eq!(d["changes"][0]["metric"], "complexity");
    assert_eq!(d["changes"][0]["before"], 1);
    assert_eq!(d["changes"][0]["after"], 10);
}

#[test]
fn agent_packets_are_scoped_and_source_is_explicit() {
    let repo = Fixture::new();
    set_functions(
        &repo,
        "src/lib.rs",
        &["amount", "compute_amount"],
        "x + 1",
        true,
    );
    let base = [
        "insights",
        "--refs",
        "target/records",
        "--format",
        "agent",
        "--focus",
        "src/lib.rs",
    ];
    let plain = repo.json(&base, 0);
    assert_eq!(plain["functions"].as_array().unwrap().len(), 2);
    assert!(!plain.to_string().contains("x + 1"));
    let mut code = base.to_vec();
    code.push("--include-code");
    let with_code = repo.json(&code, 0);
    assert!(
        with_code["functions"][0]["source"]
            .as_str()
            .unwrap()
            .contains("x + 1")
    );
    assert_eq!(plain["revision"], with_code["revision"]);
    assert!(!with_code.to_string().contains("#[test]"));
    let mut invalid = base;
    invalid[6] = "src/missing.rs";
    repo.pion(&invalid, 1);
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        repo.write(
            "target/group",
            r#"#!/usr/bin/env python3
import json,sys
packet=json.load(sys.stdin)
print(json.dumps(packet["response"]))
"#,
        );
        fs::set_permissions(
            repo.0.join("target/group"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        code.extend(["--agent", "target/group"]);
        let groups = repo.json(&code, 0);
        assert_eq!(groups, plain["response"]);
        repo.write(
            "target/group",
            "#!/bin/sh\necho '{\"groups\":[],\"revision\":\"stale\"}'\n",
        );
        repo.pion(&code, 1);
    }
}

#[test]
fn same_job_and_policy_id_cannot_hide_removed_guarantees() {
    let repo = Fixture::new();
    set_functions(&repo, "src/lib.rs", &["original"], "x + 1", true);
    repo.write("proof.txt", "reference");
    repo.commit();
    repo.write(
        "policy.toml",
        "[[rules]]\nid='boundary'\nfrom='src/lib.rs'\ndeny='src/private.rs'\nindirect=true\n",
    );
    repo.write("jobs.toml","[[checks]]\nid='invariant'\ninputs=[{kind='model',path='proof.txt'},{kind='implementation',path='src/lib.rs',symbol='sample::original'}]");
    let setup = ["--policy", "policy.toml", "--checks", "jobs.toml"];
    let base = review(&repo, &setup, 0);
    repo.write("target/baseline.json", &base.to_string());
    let mut compare = setup.to_vec();
    compare.extend(["--snapshot", "target/baseline.json", "--deny-regressions"]);
    let identical = review(&repo, &compare, 0);
    assert_eq!(
        identical["quality"]["timeline"][1]["delta"]["changes"],
        json!([])
    );
    repo.write(
        "policy.toml",
        "[[rules]]\nid='boundary'\nfrom='src/lib.rs'\ndeny='src/private.rs'\nindirect=false\n",
    );
    repo.write("jobs.toml","[[checks]]\nid='invariant'\ninputs=[{kind='implementation',path='src/lib.rs',symbol='sample::original'}]");
    set_functions(&repo, "src/lib.rs", &["new_name"], "x + 1", true);
    let updated = review(&repo, &compare, 2);
    let changes = updated["quality"]["timeline"][1]["delta"]["changes"]
        .as_array()
        .unwrap();
    for metric in [
        "boundary_unchanged",
        "verification_input",
        "verification_input_resolved",
    ] {
        assert!(
            changes
                .iter()
                .any(|c| c["direction"] == "regression" && c["metric"] == metric),
            "{changes:?}"
        );
    }
}

#[test]
fn only_reviewer_confirmed_boundaries_have_cross_domain_edges() {
    let repo = Fixture::new();
    let file = "src/lib.rs";
    set_functions(&repo, file, &["total", "charge", "bill"], "x + 1", false);
    let path = "target/records/one.json";
    let mut records: Value =
        serde_json::from_str(&std::fs::read_to_string(repo.0.join(path)).unwrap()).unwrap();
    records["affects"] = json!([
        ["sample::total", "sample::charge"],
        ["sample::total", "sample::bill"],
        ["sample::charge", "sample::bill"]
    ]);
    repo.write(path, &records.to_string());
    let baseline = review(&repo, &[], 0);
    assert_eq!(baseline["quality"]["design"]["domain_links"], json!([]));
    repo.write(
        "domain.toml",
        r#"
[[groups]]
id="pricing"
label="料金"
reason="合計額を計算する"
members=[{path="src/lib.rs",symbol="sample::total"},{path="src/lib.rs",symbol="sample::bill"}]

[[groups]]
id="payment"
label="支払い"
reason="支払いを確定する"
members=[{path="src/lib.rs",symbol="sample::charge"},{path="src/lib.rs",symbol="sample::bill"}]
"#,
    );
    let r = review(&repo, &["--responsibilities", "domain.toml"], 0);
    let d = &r["quality"]["design"];
    assert_eq!(d["totals"]["mixed_roles"], 1);
    let edges = d["domain_links"].as_array().unwrap();
    assert_eq!(edges.len(), 1);
    let edge = &edges[0];
    assert_eq!(edge["from"], "payment");
    assert_eq!(edge["to"], "pricing");
    assert_eq!(edge["references"], 1);
    assert_eq!(
        r["symbols"][edge["caller"].as_u64().unwrap() as usize]["name"],
        "sample::charge"
    );

    repo.write("target/compared.json", &r.to_string());
    let flags = [
        "--snapshot",
        "target/compared.json",
        "--responsibilities",
        "domain.toml",
        "--deny-regressions",
    ];
    records["affects"] = json!([["sample::charge", "sample::total"]]);
    repo.write(path, &records.to_string());
    let reverse = review(&repo, &flags, 0);
    let links = |report: &Value| {
        report["quality"]["timeline"][1]["delta"]["changes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["metric"] == "domain_references")
            .map(|c| json!([c["subject"], c["before"], c["after"], c["direction"]]))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        links(&reverse),
        [
            json!(["payment → pricing", 1, 0, "review"]),
            json!(["pricing → payment", 0, 1, "review"]),
        ]
    );
    let changed = std::fs::read_to_string(repo.0.join("domain.toml"))
        .unwrap()
        .replace("sample::charge", "sample::total");
    repo.write("domain.toml", &changed);
    assert!(links(&review(&repo, &flags, 0)).is_empty());
}

#[test]
fn new_complex_functions_cannot_evade_the_gate_by_a_rename() {
    let repo = Fixture::new();
    set_functions(&repo, "src/lib.rs", &["old"], "x", false);
    let baseline = review(&repo, &[], 0);
    repo.write("target/base.json", &baseline.to_string());
    set_functions(
        &repo,
        "src/lib.rs",
        &["different"],
        &format!("{} x", "if x>5{return 5;} ".repeat(9)),
        false,
    );
    let after = review(
        &repo,
        &["--snapshot", "target/base.json", "--deny-regressions"],
        2,
    );
    let first = &after["quality"]["timeline"][1]["delta"]["changes"][0];
    assert_eq!(first["metric"], "new_complexity");
    assert_eq!(first["site"]["line"], 1);
}

#[test]
fn focused_source_ends_at_the_brace_even_when_a_test_shares_the_line() {
    let repo = Fixture::new();
    let path = "src/lib.rs";
    repo.write(path,"\u{feff}pub fn first()->&'static str { \"日本語\" } #[test] fn nearby() { panic!(\"private test text\"); }\n");
    let input =
        json!({"package":"sample","definitions":[item("first",path,1)],"mentions":[],"affects":[]});
    repo.write("target/records/one.json", &input.to_string());
    let r = repo.json(
        &[
            "insights",
            "--refs",
            "target/records",
            "--format",
            "agent",
            "--focus",
            path,
            "--include-code",
        ],
        0,
    );
    assert_eq!(
        r["functions"][0]["source"],
        "fn first()->&'static str { \"日本語\" }"
    );
    assert!(!r.to_string().contains("private test text"));
}

#[test]
fn a_declared_build_file_move_keeps_the_job_and_surfaces_the_new_path() {
    let repo = Fixture::new();
    set_functions(&repo, "src/lib.rs", &["value"], "x + 1", true);
    let check = |input: &str| {
        repo.write(
            "jobs.toml",
            &format!("[[checks]]\nid='page'\ninputs=[{input}]"),
        );
    };
    check("{kind='build',path='test.old'}");
    repo.write("test.old", "check the page");
    repo.commit();
    let base = review(&repo, &["--checks", "jobs.toml"], 0);
    repo.write("target/before.json", &base.to_string());
    let compare = [
        "--checks",
        "jobs.toml",
        "--snapshot",
        "target/before.json",
        "--deny-regressions",
    ];
    repo.run("git", &["mv", "test.old", "test.ts"]);
    check("{kind='build',path='test.ts'}");
    let removed = review(&repo, &compare, 2);
    let metric = |report: &Value| report["quality"]["timeline"][1]["delta"]["changes"][0].clone();
    assert_eq!(metric(&removed)["metric"], "verification_input");
    check("{kind='build',path='test.ts',renamed_from='test.old'}");
    let moved = review(&repo, &compare, 0);
    let change = metric(&moved);
    assert_eq!(change["direction"], "review");
    assert_eq!(change["metric"], "verification_input_moved");
    assert_eq!(change["subject"], "page · build test.old → test.ts");

    // Keeping the annotation, then retiring it, must not hide a subsequent loss.
    repo.write("target/moved.json", &moved.to_string());
    let mut later = compare;
    later[3] = "target/moved.json";
    let unchanged = review(&repo, &later, 0);
    assert!(metric(&unchanged).is_null());
    check("{kind='build',path='test.ts'}");
    let retired = review(&repo, &later, 0);
    assert!(metric(&retired).is_null());
    repo.run("git", &["mv", "test.ts", "unrelated"]);
    let missing = review(&repo, &later, 2);
    assert_eq!(metric(&missing)["metric"], "verification_input_resolved");
}

#[test]
fn an_unverified_move_cannot_cover_a_missing_build_input() {
    let repo = Fixture::new();
    set_functions(&repo, "src/lib.rs", &["value"], "x + 1", true);
    repo.write("a", "original");
    repo.write("b", "existing");
    repo.write("folder/check", "existing");
    repo.write("empty", "");
    repo.write(
        "jobs.toml",
        "[[checks]]\nid='job'\ninputs=[{kind='build',path='a'},{kind='build',path='b'}]",
    );
    repo.commit();
    let base = review(&repo, &["--checks", "jobs.toml"], 0);
    repo.write("target/before.json", &base.to_string());
    repo.run("git", &["mv", "a", "new"]);
    repo.write("untracked", "file");
    let reject = |target: &str| {
        let inputs =
            format!("{{kind='build',path='{target}',renamed_from='a'}},{{kind='build',path='b'}}");
        repo.write(
            "jobs.toml",
            &format!("[[checks]]\nid='job'\ninputs=[{inputs}]"),
        );
        let result = review(
            &repo,
            &[
                "--checks",
                "jobs.toml",
                "--snapshot",
                "target/before.json",
                "--deny-regressions",
            ],
            2,
        );
        let change = &result["quality"]["timeline"][1]["delta"]["changes"][0];
        assert_eq!(change["metric"], "verification_input", "{target}");
        assert_eq!(change["direction"], "regression");
    };
    for name in ["missing", "untracked", "folder", "empty", "b"] {
        reject(name);
    }
    repo.write("a", "still here");
    reject("new");
}

#[test]
fn a_build_directory_cannot_be_replaced_by_one_of_its_files() {
    let repo = Fixture::new();
    set_functions(&repo, "src/lib.rs", &["value"], "x + 1", true);
    repo.write("suite/one", "first");
    repo.write("suite/two", "second");
    repo.write(
        "jobs.toml",
        "[[checks]]\nid='job'\ninputs=[{kind='build',path='suite'}]",
    );
    repo.commit();
    let before = review(&repo, &["--checks", "jobs.toml"], 0);
    repo.write("target/before.json", &before.to_string());
    repo.run("git", &["mv", "suite", "other"]);
    repo.write(
        "jobs.toml",
        "[[checks]]\nid='job'\ninputs=[{kind='build',path='other/one',renamed_from='suite'}]",
    );
    let report = review(
        &repo,
        &[
            "--checks",
            "jobs.toml",
            "--snapshot",
            "target/before.json",
            "--deny-regressions",
        ],
        2,
    );
    let change = &report["quality"]["timeline"][1]["delta"]["changes"][0];
    assert_eq!(change["metric"], "verification_input");
    assert_eq!(change["direction"], "regression");
}
