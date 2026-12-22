//! Exercise the selector, its serialized plan and the real Cargo invocations.
mod support;
use serde_json::{Value, json};
use support::Fixture;

fn plan(repo: &Fixture) -> Value {
    repo.json(&["plan", "--base", "HEAD", "--format", "json"], 0)
}

fn declare(repo: &Fixture, config: &str) {
    let manifest = std::fs::read_to_string(repo.0.join("Cargo.toml")).unwrap();
    repo.write(
        "Cargo.toml",
        &format!("{manifest}\n[package.metadata.pion]\n{config}\n"),
    );
    repo.commit();
}

#[test]
fn documentation_is_explicit_and_cannot_hide_a_build_input() {
    let repo = Fixture::new();
    repo.write("docs/guide.md", "first");
    repo.commit();
    repo.write("docs/guide.md", "next");
    assert_eq!(plan(&repo)["crates"]["sample"]["selection"], "all");
    repo.write(
        "src/lib.rs",
        r#"macro_rules! json { ($value:expr) => { $value } }
#[test] fn names(){
    assert_eq!(json!(["tools/guide.md"]), ["tools/guide.md"]);
}"#,
    );
    declare(&repo, "documentation = ['docs']");
    repo.write("docs/guide.md", "doc only");
    let p = repo.json(&["verify", "--base", "HEAD", "--format", "json"], 0);
    assert_eq!(p["plan"]["documentation"], json!(["docs/guide.md"]));
    assert_eq!(p["jobs"], json!([]));
    repo.write("docs/query.sql", "select 1");
    assert_eq!(plan(&repo)["crates"]["sample"]["selection"], "all");
    repo.write(
        "src/lib.rs",
        "pub const DOC:&str=include_str!(\"../docs/guide.md\");\n",
    );
    repo.commit();
    repo.write("docs/guide.md", "changed embedded text");
    assert_eq!(plan(&repo)["crates"]["sample"]["selection"], "all");
    for input in [
        r#"assert_eq!(include_str!(concat!("../docs/gui","de.md")), "guide")"#,
        r#"assert!(std::fs::read_to_string("docs/guide.md").is_ok())"#,
        r#"assert!(std::path::Path::new("docs/guide.md").exists())"#,
    ] {
        repo.write("src/lib.rs", &format!("#[test] fn reads(){{{input};}}\n"));
        repo.commit();
        repo.write("docs/guide.md", input);
        assert_eq!(
            plan(&repo)["crates"]["sample"]["selection"],
            "all",
            "{input}"
        );
    }
}

#[test]
fn a_test_root_runs_one_executable_and_a_shared_module_stays_broad() {
    let repo = Fixture::new();
    repo.write("tests/other.rs", "#[test] fn other(){ panic!() }\n");
    repo.write("tests/support/mod.rs", "pub fn helper(){}\n");
    repo.commit();
    repo.write(
        "tests/new.rs",
        "mod support;\n#[test] fn works(){ support::helper() }\n",
    );
    let verify = repo.json(
        &[
            "verify",
            "--base",
            "HEAD",
            "--stage",
            "test",
            "--execute",
            "--format",
            "json",
        ],
        0,
    );
    assert_eq!(
        verify["plan"]["crates"]["sample"]["selection"],
        json!({"targets":{"integration":["new"]}})
    );
    assert_eq!(
        verify["execution"]["jobs"][0]["tests"],
        json!(["new::works"])
    );
    let filter = repo.pion(&["plan", "--base", "HEAD", "--format", "nextest"], 0);
    assert!(
        String::from_utf8(filter.stdout)
            .unwrap()
            .contains("kind(test) & binary(=new)")
    );
    repo.commit();
    repo.write(
        "tests/support/mod.rs",
        "pub fn helper(){ unimplemented!() }\n",
    );
    assert_eq!(plan(&repo)["crates"]["sample"]["selection"], "all");
    repo.write("tests/other.rs", "mod new;\n#[test] fn other(){}\n");
    repo.commit();
    repo.write("tests/new.rs", "#[test] fn works(){}\n");
    assert_eq!(plan(&repo)["crates"]["sample"]["selection"], "all");
}

#[test]
fn declared_assets_require_valid_targets_and_do_not_override_production_changes() {
    let repo = Fixture::new();
    repo.write("tests/page.rs", "#[test] fn renders(){}\n");
    declare(
        &repo,
        "[package.metadata.pion.test-inputs]\n'page.ts'=['page']\n'unknown.ts'=['missing']",
    );
    repo.write("page.ts", "const n: number = 3;");
    assert_eq!(
        plan(&repo)["crates"]["sample"]["selection"]["targets"]["integration"],
        json!(["page"])
    );
    repo.write("src/lib.rs", "pub fn other(){}");
    assert_eq!(plan(&repo)["crates"]["sample"]["selection"], "all");
    repo.commit();
    repo.write("unknown.ts", "const a: string = '';");
    assert_eq!(plan(&repo)["crates"]["sample"]["selection"], "all");
}

#[test]
fn audit_distinguishes_identical_names_in_different_binaries() {
    let plan: pion::TestPlan = serde_json::from_value(json!({
        "crates":{"sample":{"selection":{"targets":{"integration":["chosen"]}},"reasons":[]}},
        "scenarios":{}, "uncovered":[]
    }))
    .unwrap();
    let cases = pion::audit::read_junit(
        r#"<testcase name="same" classname="sample::chosen"/>
        <testcase name="same" classname="sample::other"><failure/></testcase>
        <testcase name="same" classname="sample"/>"#,
    );
    let report = pion::audit::summarize(&plan, &cases);
    assert_eq!(report.selected, 1);
    assert_eq!(report.missed.len(), 1);
    assert_eq!(report.missed[0].binary.as_deref(), Some("other"));
    assert_eq!(
        plan.cargo_test_arguments(),
        [["--package", "sample", "--test", "chosen"]]
    );
}

fn indexed(repo: &Fixture, locations: &[(&str, &str, u32, bool)], edges: &[(&str, &str)]) -> Value {
    let id = |name: &str| format!("sample::{name}");
    let definitions: Vec<_> = locations
        .iter()
        .map(|&(name, file, line, test)| {
            json!({"id":id(name), "name":name,"file":file,"first_line":line,"last_line":line,
            "callable":true, "test":test.then_some(name)})
        })
        .collect();
    let affects: Vec<_> = edges.iter().map(|&(from, to)| [id(from), id(to)]).collect();
    repo.write(
        "target/refs/sample.json",
        &json!({"package":"sample","definitions":definitions,
        "affects":affects,"mentions":[]})
        .to_string(),
    );
    repo.json(
        &[
            "plan",
            "--base",
            "HEAD",
            "--refs",
            "target/refs",
            "--format",
            "json",
        ],
        0,
    )
}

#[test]
fn private_imports_reach_their_consumers_but_globs_stay_broad() {
    let repo = Fixture::new();
    let body = "fn run(){ chosen(); }\n#[test] fn reached(){run()}\n#[test] fn unrelated(){}\n";
    repo.write("src/lib.rs", &format!("use a::action as chosen;\n{body}"));
    repo.commit();
    let cases = &[
        ("run", "src/lib.rs", 2, false),
        ("reached", "src/lib.rs", 3, true),
        ("unrelated", "src/lib.rs", 4, true),
    ];
    let edges = &[("run", "reached")];
    repo.write("src/lib.rs", &format!("use b::action as chosen;\n{body}"));
    let p = indexed(&repo, cases, edges);
    assert_eq!(p["scopes"]["src/lib.rs"]["1"]["kind"], "import", "{p}");
    assert_eq!(
        p["crates"]["sample"]["selection"]["tests"],
        json!(["reached"])
    );
    for header in [
        "use b::*;",
        "pub use b::action as chosen;",
        "use b::action as renamed;",
    ] {
        repo.write("src/lib.rs", &format!("{header}\n{body}"));
        assert_eq!(
            indexed(&repo, cases, edges)["crates"]["sample"]["selection"],
            "all"
        );
    }
}

#[test]
fn impl_headers_reach_all_methods_and_missing_coverage_is_still_visible() {
    let repo = Fixture::new();
    let source = "struct Boxed<T>(T);\nimpl<T> Boxed<T> {\n fn one(){}\n fn two(){}\n}\n#[test] fn first(){}\n#[test] fn second(){}\n";
    repo.write("src/lib.rs", source);
    repo.commit();
    repo.write("src/lib.rs", &source.replace("impl<T>", "impl<T: Clone>"));
    let cases = &[
        ("one", "src/lib.rs", 3, false),
        ("two", "src/lib.rs", 4, false),
        ("first", "src/lib.rs", 6, true),
        ("second", "src/lib.rs", 7, true),
    ];
    let p = indexed(&repo, cases, &[("one", "first"), ("two", "second")]);
    assert_eq!(p["scopes"]["src/lib.rs"]["2"]["kind"], "impl", "{p}");
    assert_eq!(
        p["crates"]["sample"]["selection"]["tests"],
        json!(["first", "second"])
    );
    assert_eq!(
        indexed(&repo, cases, &[("one", "first")])["crates"]["sample"]["selection"],
        "all"
    );
    repo.write(
        "src/lib.rs",
        &source.replace("impl<T> Boxed", "impl<T> Other"),
    );
    assert_eq!(
        indexed(&repo, cases, &[("one", "first"), ("two", "second")])["crates"]["sample"]["selection"],
        "all"
    );
}

#[test]
fn a_module_declaration_needs_an_unambiguous_indexed_body() {
    let repo = Fixture::new();
    repo.write("src/inner.rs", "pub fn work(){}\n");
    repo.write(
        "src/lib.rs",
        "#[test] fn reached(){}\n#[test] fn unrelated(){}\n",
    );
    repo.commit();
    repo.write(
        "src/lib.rs",
        "mod inner;\n#[test] fn reached(){}\n#[test] fn unrelated(){}\n",
    );
    let cases = &[
        ("work", "src/inner.rs", 1, false),
        ("reached", "src/lib.rs", 2, true),
        ("unrelated", "src/lib.rs", 3, true),
    ];
    let p = indexed(&repo, cases, &[("work", "reached")]);
    assert_eq!(p["scopes"]["src/lib.rs"]["1"]["kind"], "module", "{p}");
    assert_eq!(
        p["crates"]["sample"]["selection"]["tests"],
        json!(["reached"])
    );
    assert_eq!(
        indexed(&repo, &cases[1..], &[])["crates"]["sample"]["selection"],
        "all"
    );
}

#[test]
fn incremental_scip_matches_fresh_and_refreshes_when_edges_change() {
    let repo = Fixture::new();
    let source = "pub fn value()->u32{1}\n#[test] fn reads(){assert_eq!(value(),1);}\n";
    repo.write("src/lib.rs", source);
    declare(&repo, "documentation=['guide.md']");
    let index = || {
        let out = repo.pion(
            &[
                "index",
                "--output",
                "target/test.scip",
                "--reuse-dir",
                "target/reuse",
                "--context",
                "fixture",
                "--incremental",
            ],
            0,
        );
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(!index().contains("Incrementally"));
    assert!(index().contains("Reused matching"));
    repo.write("guide.md", "guide");
    assert!(index().contains("Incrementally updated 0"));
    let edited = format!("// positions shift\n\n{}", source.replace("{1}", "{2}"));
    repo.write("src/lib.rs", &edited);
    let status = index();
    assert!(status.contains("Incrementally updated 1"), "{status}");
    repo.pion(&["index", "--output", "target/fresh.scip"], 0);
    let read =
        |path: &str| pion::scip::Index::decode(&std::fs::read(repo.0.join(path)).unwrap()).unwrap();
    let moved = read("target/test.scip");
    let fresh = read("target/fresh.scip");
    assert!(!moved.documents.is_empty());
    assert_eq!(moved, fresh);
    let plan = repo.json(
        &[
            "plan",
            "--base",
            "HEAD",
            "--scip",
            "target/test.scip",
            "--format",
            "json",
        ],
        0,
    );
    assert_eq!(
        plan["crates"]["sample"]["selection"]["tests"],
        json!(["reads"]),
        "{plan}"
    );
    repo.write("src/lib.rs", &edited.replace("value(),1", "2,1"));
    let result = index();
    assert!(
        !result.contains("Incrementally") && !result.contains("Reused matching"),
        "{result}"
    );
    assert_ne!(read("target/test.scip"), moved);
}

#[test]
fn prior_costs_order_targets_without_changing_coverage_or_audit() {
    let repo = Fixture::new();
    for name in ["a_slow", "z_fast"] {
        repo.write(&format!("tests/{name}.rs"), "#[test] fn same(){}\n");
    }
    repo.write(
        "target/full.xml",
        r#"<testsuites>
      <testcase name="same" classname="sample::a_slow" time="10.45"/>
      <testcase name="same" classname="sample::z_fast" time="0.01"/>
    </testsuites>"#,
    );
    let before = repo.json(
        &[
            "verify", "--base", "HEAD", "--stage", "test", "--format", "json",
        ],
        0,
    );
    let after = repo.json(
        &[
            "verify",
            "--base",
            "HEAD",
            "--stage",
            "test",
            "--timings",
            "target/full.xml",
            "--format",
            "json",
            "--execute",
            "--audit-full",
        ],
        0,
    );
    assert_eq!(before["plan"], after["plan"]);
    assert_eq!(after["jobs"][0]["timing"]["mean_us"], 10000);
    assert_eq!(after["jobs"][1]["timing"]["mean_us"], 10450000);
    assert_eq!(
        after["execution"]["jobs"][0]["tests"],
        json!(["z_fast::same"])
    );
    assert_eq!(after["execution"]["audit"]["observed"], 2);
    assert_eq!(after["execution"]["audit"]["missed"], json!([]));
    assert!(after["deferred"].as_array().unwrap().iter().all(|job| {
        job["arguments"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|arg| *arg == "--test")
            .count()
            == 2
    }));
}

#[test]
fn quick_pass_uses_real_candidates_and_never_satisfies_the_full_plan() {
    let repo = Fixture::new();
    repo.write(
        "src/lib.rs",
        "pub fn value()->u32{2}\n#[test] fn slow(){value();}\n#[test] fn cheap(){value();}\n",
    );
    repo.write("unresolved.cfg", "requires whole package");
    let plan = indexed(
        &repo,
        &[
            ("value", "src/lib.rs", 1, false),
            ("slow", "src/lib.rs", 2, true),
            ("cheap", "src/lib.rs", 3, true),
        ],
        &[("value", "slow"), ("value", "cheap")],
    );
    assert_eq!(plan["crates"]["sample"]["selection"], "all");
    repo.write(
        "target/latest.xml",
        r#"<testsuites>
        <testcase name="slow" classname="sample" time="0.08"/>
        <testcase name="cheap" classname="sample" time="0.1"><failure/></testcase>
        <testcase name="invented" classname="sample" time="0.0001"/>
    </testsuites>"#,
    );
    let args = [
        "verify",
        "--base",
        "HEAD",
        "--refs",
        "target/refs",
        "--timings",
        "target/latest.xml",
        "--first",
        "1",
        "--format",
        "json",
        "--execute",
    ];
    let fast = repo.json(&args, 0);
    let mut ranked = args[..args.len() - 1].to_vec();
    ranked.push("--prioritize-similar");
    let with_similarity = repo.json(&ranked, 0);
    assert_eq!(with_similarity["jobs"][0]["priority"]["test"], "cheap");
    assert_eq!(with_similarity["plan"], plan);
    assert_eq!(fast["plan"], plan);
    assert_eq!(fast["jobs"][0]["expected"], json!(["cheap"]));
    assert_eq!(fast["jobs"][0]["timing"]["failures"], 1);
    assert_eq!(
        fast["execution"]["jobs"][0]["tests"],
        json!(["sample::cheap"])
    );
    assert_eq!(fast["execution"]["complete"], false);
    assert_eq!(fast["deferred"][1]["kind"], "test");
    assert!(fast["deferred"][1].get("expected").is_none());
    let mut both = args.to_vec();
    both[8] = "2";
    let batch = repo.json(&both, 0);
    assert_eq!(batch["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(batch["jobs"][0]["expected"], json!(["cheap", "slow"]));
    assert_eq!(batch["jobs"][0]["timing"]["mean_us"], 180000);
    assert_eq!(
        batch["execution"]["jobs"][0]["tests"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(batch["deferred"], fast["deferred"]);
    both.push("--fail-fast");
    let separate = repo.json(&both, 0);
    assert_eq!(separate["jobs"].as_array().unwrap().len(), 2);
    assert_eq!(separate["execution"]["complete"], false);
    repo.write(
        "target/latest.xml",
        r#"<testcase name="cheap" classname="sample" time="NaN"/>"#,
    );
    repo.pion(&args, 1);
}

#[test]
fn a_helper_keeps_precise_paths_unless_the_executable_is_shared() {
    let repo = Fixture::new();
    let source = "fn helper()->u32{1}\n#[test] fn reads(){helper();}\n#[test] fn unrelated(){}\n";
    repo.write("tests/widget.rs", source);
    repo.commit();
    let locations = &[
        ("helper", "tests/widget.rs", 1, false),
        ("reads", "tests/widget.rs", 2, true),
        ("unrelated", "tests/widget.rs", 3, true),
    ];
    let edges = &[("helper", "reads")];
    let edit = source.replace("{1}", "{2}");
    repo.write("tests/widget.rs", &edit);
    let exact = indexed(&repo, locations, edges);
    assert_eq!(
        exact["crates"]["sample"]["selection"],
        json!({"tests":["reads"]})
    );
    let all = indexed(&repo, locations, &[]);
    assert_eq!(
        all["crates"]["sample"]["selection"],
        json!({"targets":{"integration":["widget"]}})
    );
    repo.write("tests/other.rs", "#[ path = \"widget.rs\" ] mod shared;\n");
    repo.commit();
    repo.write("tests/widget.rs", source);
    // The index may only report the first use of the shared file.
    let shared = indexed(&repo, locations, edges);
    assert_eq!(shared["crates"]["sample"]["selection"], "all");
}

#[test]
fn mixed_assets_and_indexed_code_run_both_obligations() {
    let repo = Fixture::new();
    repo.write("tests/page.rs", "#[test] fn renders(){sample::value();}\n");
    let source = "pub fn value()->u32{1}\n#[test] fn reads(){value();}\n#[test] fn another(){}\n";
    repo.write("src/lib.rs", source);
    declare(
        &repo,
        "[package.metadata.pion.test-inputs]\n'ui.ts'=['page']",
    );
    repo.write("ui.ts", "export const value: number = 2;\n");
    repo.write("src/lib.rs", &source.replace("{1}", "{2}"));
    let p = indexed(
        &repo,
        &[
            ("value", "src/lib.rs", 1, false),
            ("reads", "src/lib.rs", 2, true),
            ("another", "src/lib.rs", 3, true),
            ("renders", "tests/page.rs", 1, true),
        ],
        &[("value", "reads"), ("value", "renders")],
    );
    assert_eq!(
        p["crates"]["sample"]["selection"],
        json!({"targets":{"tests":["reads","renders"],"integration":["page"]}})
    );
    let v = repo.json(
        &[
            "verify",
            "--base",
            "HEAD",
            "--refs",
            "target/refs",
            "--stage",
            "test",
            "--execute",
            "--audit-full",
            "--format",
            "json",
        ],
        0,
    );
    assert_eq!(v["plan"], p);
    assert_eq!(v["execution"]["audit"]["observed"], 3);
    assert_eq!(v["jobs"][0]["witnesses"], json!(["page::renders"]));
    assert_eq!(v["jobs"][1]["expected"], json!(["reads"]));
    assert_eq!(v["execution"]["jobs"][0]["tests"], json!(["page::renders"]));
    assert_eq!(v["execution"]["jobs"][1]["tests"], json!(["sample::reads"]));
    assert!(v["deferred"].as_array().unwrap().iter().all(|j| {
        j["arguments"]
            .as_array()
            .unwrap()
            .contains(&json!("--all-targets"))
    }));
}

#[test]
fn a_replacement_import_cannot_mask_a_removed_function_or_an_implicit_call() {
    let repo = Fixture::new();
    let old = "use a::Chosen;\nfn removed(){}\n#[test] fn named(){ Chosen::call() }\n#[test] fn implicit(){ Item::call() }\n#[test] fn ignored(){}\n";
    repo.write("src/lib.rs", old);
    repo.commit();
    let new = old.replace("a::Chosen", "b::Chosen");
    repo.write("src/lib.rs", &new);
    let cases = &[
        ("named", "src/lib.rs", 3, true),
        ("implicit", "src/lib.rs", 4, true),
        ("ignored", "src/lib.rs", 5, true),
    ];
    let selection = indexed(&repo, cases, &[]);
    assert_eq!(
        selection["crates"]["sample"]["selection"]["tests"],
        json!(["implicit", "named"])
    );
    repo.write("src/lib.rs", &new.replace("fn removed(){}\n", ""));
    assert_eq!(
        indexed(
            &repo,
            &[
                ("named", "src/lib.rs", 2, true),
                ("implicit", "src/lib.rs", 3, true)
            ],
            &[]
        )["crates"]["sample"]["selection"],
        "all"
    );
}

#[test]
fn history_can_focus_a_probe_but_cannot_hide_a_second_copy_of_the_same_test() {
    let repo = Fixture::new();
    for path in ["tests/order-lines.rs", "tests/another.rs"] {
        repo.write(path, "mod shared;\n");
    }
    repo.write(
        "tests/shared/mod.rs",
        "#[test] fn reads(){sample::value();}\n",
    );
    repo.commit();
    repo.write("src/lib.rs", "pub fn value()->u32{2}\n");
    indexed(
        &repo,
        &[
            ("value", "src/lib.rs", 1, false),
            ("shared::reads", "tests/shared/mod.rs", 1, true),
        ],
        &[("value", "shared::reads")],
    );
    let first = r#"<testcase name="shared::reads" classname="sample::order-lines" time="0.01"/>"#;
    repo.write("target/previous.xml", first);
    let run = |flags: &[&str]| {
        let mut args = vec![
            "verify",
            "--base",
            "HEAD",
            "--refs",
            "target/refs",
            "--timings",
            "target/previous.xml",
            "--format",
            "json",
            "--execute",
        ];
        args.extend_from_slice(flags);
        repo.json(&args, 0)
    };
    let probe = run(&["--first", "1"]);
    assert_eq!(
        probe["execution"]["jobs"][0]["tests"],
        json!(["order_lines::shared::reads"])
    );
    assert_eq!(probe["execution"]["complete"], false);
    let regular = run(&["--stage", "test"]);
    assert_eq!(probe["deferred"][1], regular["jobs"][0]);
    let actual = &regular["execution"]["jobs"][0]["tests"];
    assert_eq!(actual.as_array().unwrap().len(), 2);
    assert!(
        actual
            .as_array()
            .unwrap()
            .contains(&json!("another::shared::reads"))
    );
    let other = r#"<testcase name="shared::reads" classname="sample::another" time="0.02"/>"#;
    repo.write(
        "target/previous.xml",
        &format!("<testsuite>{first}{other}</testsuite>"),
    );
    let ambiguous = run(&["--first", "1"]);
    assert_eq!(&ambiguous["execution"]["jobs"][0]["tests"], actual);
}
