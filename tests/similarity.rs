//! The inputs are local compiler records, so expected distances can be
//! derived by hand without any model, provider, or running Cargo tests.
mod support;

use serde_json::{Value, json};
use support::Fixture;

fn graph() -> Fixture {
    let repo = Fixture::new();
    let names = [
        "first", "second", "driver", "other", "isolated", "a_test", "b_test", "c_test",
    ];
    let mut lines = vec![];
    let mut definitions = vec![];
    for (idx, name) in names.iter().enumerate() {
        let is_test = name.ends_with("_test");
        let prefix = if is_test { "#[test] " } else { "" };
        let mut item = json!({"id":format!("sample::{name}"),"name":name,"file":"src/lib.rs","callable":true,
                             "first_line":idx+1,"last_line":idx+1});
        if is_test {
            item["test"] = json!(name);
        }
        let body = match *name {
            "driver" => "first(); second();",
            "a_test" => "first();",
            "b_test" => "second();",
            "c_test" => "driver();",
            _ => "",
        };
        lines.push(format!("{prefix}fn {name}(){{{body}}}"));
        definitions.push(item);
    }
    // first and second have a common caller and no direct edge. They share
    // one of three tests. The direction of driver -> first matters.
    let affects = json!([
        ["sample::first", "sample::driver"],
        ["sample::second", "sample::driver"],
        ["sample::first", "sample::a_test"],
        ["sample::second", "sample::b_test"],
        ["sample::driver", "sample::c_test"]
    ]);
    repo.write("src/lib.rs", &lines.join("\n"));
    repo.write(
        "target/refs/sample.json",
        &json!({"package":"sample","definitions":definitions,"mentions":[],"affects":affects})
            .to_string(),
    );
    repo
}

fn review(repo: &Fixture, flags: &[&str], exit: i32) -> Value {
    let mut args = vec!["insights", "--refs", "target/refs", "--format", "json"];
    args.extend(flags);
    repo.json(&args, exit)
}

fn id(report: &Value, name: &str) -> usize {
    report["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .position(|s| s["name"] == name)
        .unwrap()
}

#[test]
fn common_caller_and_shared_test_are_separate_and_zero_is_not_unknown() {
    let repo = graph();
    let before = review(&repo, &[], 0);
    let sim = &before["quality"]["similarity"];
    assert_eq!(sim["functions"], 5, "{sim}");
    assert_eq!(sim["structural_vectors"], 3);
    assert_eq!(sim["dimensions"]["structure"], 3);
    assert_eq!(sim["dimensions"]["tests"], 3);
    let modules = &before["quality"]["design"]["modules"];
    assert_eq!(modules[0]["vector_functions"], 3);
    // Three measurable functions, pairwise cosines 1,0,0.
    assert_eq!(modules[0]["structural_similarity_percent"], 33);
    assert_eq!(modules[0]["cohesion_percent"], 30);
    let r = review(&repo, &["--near", "src/lib.rs:1"], 0);
    assert_eq!(r, review(&repo, &["--near", "sample::first()"], 0));
    assert_eq!(r["neighbors"].as_array().unwrap().len(), 1);
    let n = &r["neighbors"][0];
    assert_eq!(n["function"]["name"], "sample::second");
    assert_eq!(n["direct"], false);
    assert_eq!(n["cosine"], 1.0);
    assert_eq!(n["distance"], 0.0);
    assert!(n["scores"]["meaning"].is_null() && n["scores"]["data"].is_null());
    assert!(
        n["shared"]
            .as_array()
            .unwrap()
            .contains(&json!("called or referenced by sample::driver"))
    );
    let shared = 1.0_f64 + (6.0_f64 / 4.0).ln();
    let only = 1.0_f64 + (6.0_f64 / 2.0).ln();
    let expected = shared.powi(2) / (shared.powi(2) + only.powi(2));
    assert!((n["scores"]["tests"].as_f64().unwrap() - expected).abs() < 1e-10);
    let direct = review(
        &repo,
        &["--near", "sample::first", "--against", "sample::driver"],
        0,
    );
    assert_eq!(direct["neighbors"][0]["direct"], true);
    assert_eq!(direct["neighbors"][0]["cosine"], 0.0);
    assert_eq!(direct["neighbors"][0]["distance"], 1.0);
    let missing = review(
        &repo,
        &["--near", "sample::first", "--against", "sample::isolated"],
        0,
    );
    assert!(missing["neighbors"][0]["cosine"].is_null());
    assert!(missing["neighbors"][0]["distance"].is_null());
    let no_vectors = review(&repo, &["--near", "sample::isolated"], 0);
    assert_eq!(no_vectors["comparable"], 0);
    assert_eq!(no_vectors["neighbors"], json!([]));
    let no_match = repo.pion(
        &[
            "insights",
            "--refs",
            "target/refs",
            "--near",
            "src/lib.rs:99",
        ],
        1,
    );
    assert!(String::from_utf8_lossy(&no_match.stderr).contains("no production function"));
    let text = repo.pion(
        &[
            "insights",
            "--refs",
            "target/refs",
            "--near",
            "sample::first",
        ],
        0,
    );
    assert!(String::from_utf8_lossy(&text.stdout).contains("sample::driver"));
}

#[test]
fn optional_vectors_are_bound_to_the_graph_and_do_not_change_selection_or_the_gate() {
    let repo = graph();
    let before = review(&repo, &[], 0);
    let first = id(&before, "sample::first");
    let other = id(&before, "sample::other");
    let second = id(&before, "sample::second");
    let rows = json!([
        {"function":first,"values":[3,4]},
        {"function":other,"values":[6,8]},
        {"function":second,"values":[-3,-4]}
    ]);
    let input = json!({"revision":before["quality"]["design"]["revision"],"model":"local-v1","vectors":rows});
    repo.write("target/embedding.json", &input.to_string());
    repo.write("target/before.json", &before.to_string());
    let flags = ["--embeddings", "target/embedding.json"];
    let complete = review(
        &repo,
        &[
            flags[0],
            flags[1],
            "--snapshot",
            "target/before.json",
            "--deny-regressions",
        ],
        0,
    );
    assert_eq!(before["quality"]["design"], complete["quality"]["design"]);
    assert_eq!(
        complete["quality"]["timeline"][1]["delta"]["changes"],
        json!([])
    );
    assert_eq!(
        complete["quality"]["similarity"]["embeddings"]["model"],
        "local-v1"
    );
    assert!(!complete.to_string().contains("\"values\":[6,8]"));
    let query = review(
        &repo,
        &[
            flags[0],
            flags[1],
            "--near",
            &first.to_string(),
            "--axis",
            "meaning",
        ],
        0,
    );
    let values = &query["neighbors"];
    assert_eq!(values[0]["function"]["id"], other);
    assert_eq!(values[0]["distance"], 0.0);
    assert!(values[0]["scores"]["structure"].is_null());
    assert_eq!(values[1]["function"]["id"], second);
    assert_eq!(values[1]["distance"], 2.0);
    let structural = review(
        &repo,
        &[
            flags[0],
            flags[1],
            "--near",
            "sample::first",
            "--limit",
            "1",
        ],
        0,
    );
    assert_eq!(structural["neighbors"][0]["function"]["id"], second);
    let invalid = |field: &str, value: Value, needle: &str| {
        let mut bad = input.clone();
        bad[field] = value;
        repo.write("target/embedding.json", &bad.to_string());
        let out = repo.pion(
            &["insights", "--refs", "target/refs", flags[0], flags[1]],
            1,
        );
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(needle), "{err}");
    };
    invalid("revision", json!("old"), "different graph");
    invalid("vectors", json!([rows[0], rows[0]]), "duplicate");
    invalid(
        "vectors",
        json!([rows[0],{"function":other,"values":[1]}]),
        "dimensions",
    );
    invalid(
        "vectors",
        json!([{"function":first,"values":[0,0]}]),
        "non-zero",
    );
    invalid(
        "vectors",
        json!([{"function":999999,"values":[1,2]}]),
        "unknown",
    );
    invalid("model", json!(" "), "model ID");
}

#[test]
fn job_ids_only_contribute_for_available_invariant_inputs() {
    let repo = graph();
    let manifest = r#"
[[checks]]
id="same-rule"
invariant="The same limit applies."
inputs=[{kind="implementation",path="src/lib.rs",symbol="sample::first"},
        {kind="implementation",path="src/lib.rs",symbol="sample::other"}]
[[checks]]
id="build"
inputs=[{kind="implementation",path="src/lib.rs"}]
"#;
    repo.write("checks.toml", manifest);
    let result = review(
        &repo,
        &[
            "--checks",
            "checks.toml",
            "--near",
            "sample::first",
            "--axis",
            "specification",
        ],
        0,
    );
    assert_eq!(result["comparable"], 1, "{result}");
    let n = &result["neighbors"][0];
    assert_eq!(n["function"]["name"], "sample::other");
    assert_eq!(n["cosine"], 1.0);
    assert_eq!(n["shared"], json!(["invariant same-rule"]));
}

#[test]
fn file_history_is_context_and_does_not_invent_a_function_dependency() {
    let repo = Fixture::new();
    let mut definitions = vec![];
    for name in ["left", "right"] {
        definitions.push(
            json!({"id":format!("sample::{name}"),"name":name,"callable":true,
            "file":format!("src/{name}.rs"),"first_line":1,"last_line":1}),
        );
    }
    repo.write(
        "target/refs/sample.json",
        &json!({"package":"sample","definitions":definitions,
        "mentions":[],"affects":[]})
        .to_string(),
    );
    for n in 0..4 {
        repo.write("src/left.rs", &format!("fn left()->usize{{{n}}}\n"));
        if n < 3 {
            repo.write("src/right.rs", &format!("fn right()->usize{{{n}}}\n"));
        }
        repo.commit();
    }
    let top = review(&repo, &["--history", "10"], 0);
    assert_eq!(top["quality"]["similarity"]["pairs"], json!([]));
    let by_file = review(
        &repo,
        &[
            "--near",
            "sample::right",
            "--axis",
            "history",
            "--history",
            "10",
        ],
        0,
    );
    let pair = &by_file["neighbors"][0];
    assert_eq!(pair["direct"], false);
    assert_eq!(
        pair["shared"],
        json!(["files changed together in 3 commits"])
    );
    assert!(pair["scores"]["structure"].is_null());
    assert!((pair["cosine"].as_f64().unwrap() - 3.0 / 12.0_f64.sqrt()).abs() < 1e-12);
    let short = review(
        &repo,
        &[
            "--near",
            "sample::right",
            "--axis",
            "history",
            "--history",
            "2",
        ],
        0,
    );
    assert_eq!(short["comparable"], 0);
}

#[test]
fn a_truncated_test_set_is_unavailable_and_does_not_change_reachability() {
    let repo = Fixture::new();
    let mut definitions = vec![];
    let mut lines = vec![];
    let mut affects = vec![];
    for name in ["exact", "overflow"] {
        lines.push(format!("fn {name}(){{}}"));
        definitions.push(
            json!({"id":format!("sample::{name}"),"name":name,"file":"src/lib.rs",
            "first_line":lines.len(),"last_line":lines.len(),"callable":true}),
        );
    }
    for i in 0..65 {
        let name = format!("case_{i}");
        let id = format!("sample::{name}");
        let body = if i < 64 {
            affects.push(json!(["sample::exact", id]));
            "exact(); overflow();"
        } else {
            "overflow();"
        };
        affects.push(json!(["sample::overflow", id]));
        lines.push(format!("#[test] fn {name}(){{{body}}}"));
        definitions.push(json!({"id":id,"name":name,"test":name,"file":"src/lib.rs",
            "first_line":lines.len(),"last_line":lines.len(),"callable":true}));
    }
    repo.write("src/lib.rs", &lines.join("\n"));
    repo.write(
        "target/refs/sample.json",
        &json!({"package":"sample","definitions":definitions,
        "mentions":[],"affects":affects})
        .to_string(),
    );
    let report = review(&repo, &[], 0);
    let sim = &report["quality"]["similarity"];
    assert_eq!(sim["test_overflow"], 1);
    assert_eq!(sim["dimensions"]["tests"], 64);
    for name in ["sample::exact", "sample::overflow"] {
        let function = id(&report, name).to_string();
        assert_eq!(
            report["quality"]["functions"][&function]["test_witnesses"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
    let pair = review(
        &repo,
        &[
            "--near",
            "sample::exact",
            "--against",
            "sample::overflow",
            "--axis",
            "tests",
        ],
        0,
    );
    assert!(pair["neighbors"][0]["distance"].is_null());
}

#[test]
fn unrelated_growth_does_not_flag_a_local_change_and_shared_counts_are_not_sampled() {
    let repo = Fixture::new();
    let setup = |extra: usize, both: bool| {
        let mut definitions = vec![];
        let mut lines = vec![];
        let mut affects = vec![];
        for name in ["A", "B", "C", "D", "E"] {
            lines.push(format!("const {name}: usize = 1;"));
            definitions.push(
                json!({"id":format!("sample::{name}"),"name":name,"file":"src/lib.rs",
                "first_line":lines.len(),"last_line":lines.len(),"callable":false}),
            );
        }
        for function in ["alpha", "beta"] {
            let terms = if function == "alpha" || both {
                "A+B+C+D+E"
            } else {
                "A"
            };
            lines.push(format!("fn {function}()->usize{{{terms}}}"));
            definitions.push(
                json!({"id":format!("sample::{function}"),"name":function,"file":"src/lib.rs",
                "first_line":lines.len(),"last_line":lines.len(),"callable":true}),
            );
            for t in terms.split('+') {
                affects.push(json!([
                    format!("sample::{t}"),
                    format!("sample::{function}")
                ]));
            }
        }
        repo.write("src/lib.rs", &lines.join("\n"));
        let mut more = vec![];
        for i in 0..extra {
            let name = format!("extra_{i}");
            more.push(format!("fn {name}()->usize{{{i}}}"));
            definitions.push(
                json!({"id":format!("sample::{name}"),"name":name,"file":"src/other.rs",
                "first_line":i+1,"last_line":i+1,"callable":true}),
            );
        }
        repo.write("src/other.rs", &more.join("\n"));
        repo.write(
            "target/refs/sample.json",
            &json!({"package":"sample","definitions":definitions,
            "mentions":[],"affects":affects})
            .to_string(),
        );
    };
    setup(0, false);
    let base = review(&repo, &[], 0);
    let mean = |report: &Value| {
        report["quality"]["design"]["modules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["path"] == "src/lib.rs")
            .unwrap()["structural_similarity_percent"]
            .as_u64()
            .unwrap()
    };
    let expected = 1.0 / (1.0 + 4.0 * (1.0 + (3.0_f64 / 2.0).ln()).powi(2)).sqrt();
    assert_eq!(mean(&base), (100.0 * expected).round() as u64);
    repo.write("target/before.json", &base.to_string());
    let flags = ["--snapshot", "target/before.json", "--deny-regressions"];
    let filtered = review(&repo, &["--near", "sample::beta", "--min-shared", "2"], 0);
    assert_eq!(filtered["comparable"], 1);
    assert_eq!(filtered["neighbors"], json!([]));
    setup(25, false);
    let grown = review(&repo, &flags, 0);
    assert_ne!(mean(&base), mean(&grown));
    let changed = |report: &Value| {
        report["quality"]["timeline"][1]["delta"]["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| {
                c["metric"] == "structural_similarity_percent"
                    && c["subject"] == "src/lib.rs"
                    && c["direction"] == "review"
            })
    };
    assert!(!changed(&grown));
    setup(25, true);
    let edited = review(&repo, &flags, 0);
    assert_eq!(mean(&edited), 100);
    assert!(changed(&edited));
    let rank = review(&repo, &["--near", "sample::alpha", "--min-shared", "5"], 0);
    assert_eq!(rank["neighbors"][0]["shared_count"], 5);
    assert_eq!(rank["neighbors"][0]["shared"].as_array().unwrap().len(), 3);
    let packet = repo.json(
        &[
            "insights",
            "--refs",
            "target/refs",
            "--format",
            "agent",
            "--focus",
            "src/lib.rs",
        ],
        0,
    );
    assert_eq!(
        packet["similarity"]["pairs"][0]["shared_counts"]["structure"],
        5
    );
    let other = repo.json(
        &[
            "insights",
            "--refs",
            "target/refs",
            "--format",
            "agent",
            "--focus",
            "src/other.rs",
        ],
        0,
    );
    assert_eq!(other["similarity"]["pairs"], json!([]));
    let err = repo.pion(
        &[
            "insights",
            "--refs",
            "target/refs",
            "--near",
            "sample::alpha",
            "--axis",
            "meaning",
            "--min-shared",
            "2",
        ],
        1,
    );
    assert!(String::from_utf8_lossy(&err.stderr).contains("cannot count features"));
}

#[test]
fn a_common_feature_still_participates_in_exact_queries_and_file_means() {
    let repo = Fixture::new();
    let mut lines = vec!["const LIMIT:usize = 1;".to_owned()];
    let mut definitions = vec![
        json!({"id":"sample::LIMIT","name":"LIMIT","file":"src/lib.rs","callable":false,"first_line":1,"last_line":1}),
    ];
    let mut affects = vec![];
    for i in 0..513 {
        let name = format!("op{i:03}");
        lines.push(format!("fn {name}()->usize{{LIMIT}}"));
        definitions.push(
            json!({"id":format!("sample::{name}"),"name":name,"file":"src/lib.rs",
            "first_line":lines.len(),"last_line":lines.len(),"callable":true}),
        );
        affects.push(json!(["sample::LIMIT", format!("sample::{name}")]));
    }
    repo.write("src/lib.rs", &lines.join("\n"));
    repo.write(
        "target/refs/sample.json",
        &json!({"package":"sample","definitions":definitions,
        "mentions":[],"affects":affects})
        .to_string(),
    );
    let report = review(&repo, &[], 0);
    let sim = &report["quality"]["similarity"];
    assert_eq!(sim["common_features"], 1);
    assert_eq!(sim["pairs"], json!([]));
    assert_eq!(
        report["quality"]["design"]["modules"][0]["structural_similarity_percent"],
        100
    );
    let request = |limit: &str| review(&repo, &["--near", "sample::op000", "--limit", limit], 0);
    let focused = request("2");
    assert_eq!(focused["comparable"], 512);
    assert_eq!(focused["neighbors"].as_array().unwrap().len(), 2);
    assert_eq!(focused["neighbors"][0]["function"]["name"], "sample::op001");
    assert_eq!(focused["neighbors"][1]["function"]["name"], "sample::op002");
    assert_eq!(focused["neighbors"][0]["cosine"], 1.0);
    let empty = request("0");
    assert_eq!(empty["comparable"], 512);
    assert_eq!(empty["neighbors"], json!([]));
}
