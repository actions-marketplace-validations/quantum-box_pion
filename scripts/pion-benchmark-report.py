#!/usr/bin/env python3
"""Recompute public benchmark results from one downloaded Actions run."""

import argparse
import csv
import hashlib
import json
from pathlib import Path
import xml.etree.ElementTree as ET


CORPUS = Path(__file__).resolve().parents[1] / "benchmarks/public/corpus.json"
REFERENCES = ("scip", "compiler_refs")
STAGES = {"before": "pion-before", "guard": "pion-guard", "after": "pion-public"}


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def check(condition, path, message):
    if not condition:
        raise ValueError(f"{path}: {message}")


def identities(pairs):
    return sorted(tuple(pair) for pair in pairs)


def fingerprint(cases):
    data = json.dumps(sorted(cases), separators=(",", ":")).encode()
    return hashlib.sha256(data).hexdigest()


def junit(path):
    outcomes = {}
    for case in ET.parse(path).iter("testcase"):
        if case.find("skipped") is not None:
            continue
        key = case.attrib["classname"], case.attrib["name"]
        check(key not in outcomes, path, f"duplicate test {key}")
        outcomes[key] = case.find("failure") is not None or case.find("error") is not None
    return outcomes


def failures(outcomes):
    return sorted(key for key, failed in outcomes.items() if failed)


def inventory(path):
    return {
        (binary, name)
        for binary, suite in read(path)["rust-suites"].items()
        for name, test in suite.get("testcases", {}).items()
        if test["kind"] == "test" and not test["ignored"] and test["filter-match"]["status"] == "matches"
    }


def check_audit(path, full, measured, missed):
    audit = read(path)
    counts = [audit[key] for key in ("observed", "failed", "selected")]
    check(counts == [len(full), len(failures(full)), len(measured)], path, "audit counts differ")
    missed_names = sorted((binary.split("::", 1)[0], test) for binary, test in missed)
    actual = sorted((entry["package"], entry["test"]) for entry in audit["missed"])
    check(actual == missed_names, path, "audit identities differ")


def check_records(folder, metrics):
    records = list(folder.glob("compiler-check-*/references/*.json"))
    check(metrics["failed_records"] == 0 and len(records) == metrics["record_files"] > 0 and
          sum(p.stat().st_size for p in records) == metrics["record_bytes"], folder, "missing compiler records")
    for record in records:
        check("definitions" in read(record), record, "invalid compiler record")
    return len(records)


def selection(folder, method, report, full):
    xml = folder / f"{method}.xml"
    listing = folder / f"{method}-inventory.json"
    if xml.exists():
        measured = junit(xml)
        evidence = "executed"
    elif listing.exists():
        measured = {key: full[key] for key in inventory(listing)}
        evidence = "nextest-list"
    elif method == "path_rules":
        # The pinned Crossbeam change belongs to crossbeam-utils. Every
        # workspace package in this run is in its frozen downstream table.
        rules = read(folder.parent / "path-rules.json")
        owners = {owner for prefix, owner in rules["prefixes"].items()
                  for path in report["changed_paths"] if path.startswith(prefix)}
        packages = {pkg for owner in owners for pkg in rules["downstream"][owner]}
        measured = {key: bad for key, bad in full.items() if key[0].split("::", 1)[0] in packages}
        evidence = "full suite filtered by package"
    else:
        measured = {}
        evidence = "empty selection"

    if xml.exists() and listing.exists():
        check(measured.keys() == inventory(listing), xml, "inventory and execution differ")
    check(all(full.get(k) == v for k, v in measured.items()), xml, "outcome disagrees with full suite")
    missed = sorted(set(failures(full)) - set(failures(measured)))
    stats = report["methods"][method]
    check(stats["selected"] == len(measured) and stats["executed"] == xml.exists(), xml, "wrong selection size or source")
    check(identities(stats["missed_failures"]) == missed, xml, "wrong missed failures")
    check(stats["test_ids_sha256"] == fingerprint(measured), xml, "wrong test identities")
    if method in REFERENCES:
        check_audit(folder / f"{method}-audit.json", full, measured, missed)
    return set(measured), {
        "selected": len(measured), "missed_failures": missed, "evidence": evidence,
        "test_ids_sha256": fingerprint(measured),
    }


def regression(directory, job_url, project, profile, sha, rows=None):
    after, = directory.glob("*/revisions.json")
    case = after.parent.name
    base, _, suffix = case.partition("-")
    config = profile["regressions"][base]
    revisions = read(after)
    check(revisions["after"] == sha, after, "run SHA differs")
    paired = directory.with_name(directory.name + "-paired")
    index = paired / "pion-public" / case / "index.scip"
    index_hash = hashlib.sha256(index.read_bytes()).hexdigest()
    full = junit(after.parent / "full.xml")
    expected = identities(config["expected_failures"])
    changed = list(config["paths"])
    extra = profile["mixed_change"] if suffix == "mixed" else None
    if extra:
        expected += identities(extra["expected_failures"])
        changed.extend(extra["paths"])
    check(full and failures(full) == sorted(expected), directory, "unexpected failure set")
    candidate = read(after.parent / "summary.json")
    result = {
        "case": directory.name, "project": project, "upstream_revision": candidate["head"], "ci_job": job_url,
        "pion": revisions, "features": candidate["features"], "changed_paths": sorted(changed),
        "patch": extra["inverse_patch"] if extra else config.get("inverse_patch"),
        "source_patch_sha256": candidate["source_patch_sha256"], "scip_index_sha256": index_hash,
        "full": {"selected": len(full), "failures": failures(full), "test_ids_sha256": fingerprint(full)},
    }
    columns = {"path_rules": set(full)}
    for stage, tag in STAGES.items():
        raw = paired / tag / case
        folder = after.parent if stage == "after" else raw
        report = read(folder / "summary.json")
        control = junit(folder / "fixed-positive-control.xml")
        check(control.keys() == full.keys() and not failures(control), folder, "failed fixed control")
        check(junit(folder / "full.xml") == full, folder, "full outcomes differ between versions")
        if extra:
            isolated = junit(folder / "extra-only-control.xml")
            check(isolated.keys() == full.keys() and failures(isolated) == identities(extra["expected_failures"]),
                  folder, "injected failure is not isolated")
            result["extra_only_failures"] = failures(isolated)
        check(report["failures"] == len(expected) and identities(report["expected_failures"]) == sorted(expected),
              folder, "failure count or identities differ")
        check(report["head"] == candidate["head"] == report["base"] and report["head"].startswith(base),
              folder, "wrong upstream revision")
        check(report["features"] == config.get("features", []) and report["toolchain"] == candidate["toolchain"],
              folder, "different features or toolchain")
        check(sorted(report["changed_paths"]) == sorted(changed) and
              report["source_patch_sha256"] == candidate["source_patch_sha256"], folder, "different source patch")
        check(report["scip_index_sha256"] == index_hash and (report["seconds"]["index"] is not None) == (stage == "after"),
              folder, "SCIP index or reuse differs")
        result[stage] = {"compiler_record_files": check_records(raw, report["compiler_recording"])}
        sets = {}
        for method in ("full", "path_rules", *REFERENCES):
            sets[method], stats = selection(folder, method, report, full)
            if method != "full":
                result[stage][method] = stats
        check(sets["path_rules"] == sets["full"], folder, "path rule did not select full suite")
        for method in REFERENCES:
            columns[f"{method}_{stage}"] = sets[method]
        if stage == "after":
            selected = sets
        scip = read(folder / "scip.json")["crates"]
        fallbacks = {reason["cause"]["cause"] for crate in scip.values()
                     for reason in crate["reasons"] if reason["reason"] == "fell_back"}
        if fallbacks:
            result[stage]["scip_fallbacks"] = sorted(fallbacks)

    for method in REFERENCES:
        check(result["after"][method]["evidence"] == "executed", directory, f"no {method} execution")
        plans = read(after.parent / f"{method}.json")["crates"]
        result[method + "_paths_to_failures"] = {
            name: plans[binary.split("::", 1)[0]]["test_paths"][name] for binary, name in failures(full)
        }
    shared = selected["scip"] & selected["compiler_refs"]
    result["selection_overlap"] = {
        "shared": len(shared), "scip_only": len(selected["scip"] - shared),
        "compiler_only": len(selected["compiler_refs"] - shared),
    }
    times = candidate["seconds"]
    recording = candidate["compiler_recording"]
    result["seconds"] = {k: round(v, 4) for k, v in {
        "path_rules": times["path"], "scip_index": times["index"], "scip_plan": times["scip_plan"],
        "plain_check": recording["plain_check"], "record_check": recording["record_check"],
        "compiler_plan": recording["compiler_plan"],
        "full_run": candidate["methods"]["full"]["seconds"],
        "scip_run": candidate["methods"]["scip"]["seconds"],
        "compiler_run": candidate["methods"]["compiler_refs"]["seconds"],
    }.items()}
    path_run = candidate["methods"]["path_rules"]["seconds"]
    result["seconds"]["path_run"] = None if path_run is None else round(path_run, 4)
    if rows is not None:
        for key in sorted(full):
            rows.append({
                "case": directory.name, "binary_id": key[0], "test": key[1], "failed": int(full[key]),
                **{column: int(key in cases) for column, cases in columns.items()},
            })
    return result


def history_ranges(directory, profile, records=None):
    full_inventory, = directory.glob("*/full-inventory.json")
    full = inventory(full_inventory)
    ranges = []
    for path in sorted(directory.glob("*/summary.json")):
        data = read(path)
        check(data["head"] == profile["anchor"] and data["failures"] is None and
              data["compiler_recording"]["failed_records"] == 0, path, "unexpected history inputs")
        row = {key: data[key] for key in ("base", "sample_revision")}
        if records and data["compiler_recording"]["record_check"] is not None:
            check_records(records / path.parent.name, data["compiler_recording"])
        for method in ("full", "path_rules", *REFERENCES):
            stats = data["methods"][method]
            selected = full
            if method in REFERENCES:
                listing = path.parent / f"{method}-inventory.json"
                selected = inventory(listing) if listing.exists() else set()
            check(selected <= full and len(selected) == stats["selected"] and
                  fingerprint(selected) == stats["test_ids_sha256"] and stats["missed_failures"] is None,
                  path, f"{method} inventory differs")
            row[method] = len(selected)
            if method in REFERENCES:
                row[method + "_ids_sha256"] = fingerprint(selected)
        ranges.append(row)
    check(len({r["base"] for r in ranges}) == profile["history_count"], directory, "history ranges missing")
    return ranges


def history(directory, job_url, project, profile):
    result = {
        "project": project, "head": profile["anchor"], "ci_job": job_url,
        "observed_by": "nextest-list", "missed_failures": None,
    }
    if "target_order" in profile:
        evidence = directory.with_name(directory.name + "-repeat")
        repeat = evidence / "pion-repeat"
        ranges = history_ranges(directory, profile, evidence / "pion-public")
        check(ranges == history_ranges(repeat, profile, repeat), repeat, "test identities changed on repeat")
        result["build_jobs_with_identical_selections"] = [2, 1]
        result["ranges"] = ranges
    else:
        result["ranges"] = history_ranges(directory, profile)
    return result


def target_order(directory, config, replay):
    package, target = config["package"], config["target"]
    binary = f"{package}::{target}"
    expected = sorted((binary, name) for name in config["expected_failures"])
    full = junit(directory / "order-after" / "full.xml")
    check(failures(full) == expected, directory, "unexpected target failures")
    result = {
        "ci_job": replay["ci_job"], "upstream_revision": config["revision"],
        "planner": replay["pion"]["after"], "patch": config["inverse_patch"],
        "features": config["features"], "full": len(full), "failures": expected,
        "test_ids_sha256": fingerprint(full),
    }
    for stage in ("before", "after"):
        folder = directory / f"order-{stage}"
        report = read(folder / "order.json")
        clean = junit(folder / "fixed.xml")
        check(clean.keys() == full.keys() and not failures(clean) and junit(folder / "full.xml") == full,
              folder, "target controls differ")
        check(report["head"] == config["revision"] and report["full"] == len(full) and
              report["test_ids_sha256"] == fingerprint(full) and identities(report["failures"]) == expected,
              folder, "target inputs differ")
        check(result.setdefault("source_patch_sha256", report["source_patch_sha256"]) == report["source_patch_sha256"],
              folder, "target source patch differs")
        result[stage] = {"wrapper": replay["pion"]["guard" if stage == "before" else "after"]}
        for order in ("test_first", "bench_first"):
            run = folder / order.replace("_", "-")
            stats = report["orders"][order]
            selected = junit(run / "selected.xml")
            missed = sorted(set(expected) - selected.keys())
            check(all(full.get(k) == v for k, v in selected.items()) and stats["selected"] == len(selected) and
                  identities(stats["missed_failures"]) == missed and stats["test_ids_sha256"] == fingerprint(selected),
                  run, "target selection differs")
            check_audit(run / "selected-audit.json", full, selected, missed)
            descriptors = {}
            for record in (run / "references").glob(f"{target}*.test.json"):
                definitions = read(record)["definitions"]
                source, = {item["file"] for item in definitions if "file" in item}
                check(source not in descriptors, record, "duplicate target source")
                descriptors[source] = sum("test" in item for item in definitions)
            check(len(descriptors) == stats["target_records"], run, "wrong target record count")
            if stage == "after":
                check(descriptors == {f"{package}/tests/{target}.rs": len(full), f"{package}/benches/{target}.rs": 0}
                      and sorted(selected) == expected, run, "target lost tests or counted benchmarks")
            result[stage][order] = {**stats, "test_descriptors": dict(sorted(descriptors.items()))}
    return result


def check_published():
    """Recount each selection and its misses after Actions artifacts expire."""
    report = read(CORPUS.parent / "ci-reference-selection.json")
    corpus = read(CORPUS)
    path = CORPUS.parent / "ci-reference-tests.csv"
    with path.open(encoding="utf-8", newline="") as stream:
        rows = list(csv.DictReader(stream))
    check({row["case"] for row in rows} == {case["case"] for case in report["cases"]}, path, "case set differs")
    table = []
    for case in report["cases"]:
        name = case["case"]
        group = [row for row in rows if row["case"] == name]
        tests = {(row["binary_id"], row["test"]): row for row in group}
        check(len(tests) == len(group) == case["full"]["selected"] and
              fingerprint(tests) == case["full"]["test_ids_sha256"], name, "full inventory differs")

        def members(column):
            check(all(row[column] in ("0", "1") for row in group), name, f"invalid flag in {column}")
            return {key for key, row in tests.items() if row[column] == "1"}

        failed = members("failed")
        profile = corpus[case["project"]]
        expected = identities(profile["regressions"][case["upstream_revision"][:7]]["expected_failures"])
        if name.endswith("-mixed"):
            expected += identities(profile["mixed_change"]["expected_failures"])
        check(sorted(failed) == identities(case["full"]["failures"]) == sorted(expected), name, "failed tests differ")
        counts = {}
        for stage in STAGES:
            for method in ("path_rules", *REFERENCES):
                column = method if method == "path_rules" else f"{method}_{stage}"
                selected = members(column)
                stats = case[stage][method]
                check(len(selected) == stats["selected"] and fingerprint(selected) == stats["test_ids_sha256"] and
                      sorted(failed - selected) == identities(stats["missed_failures"]), name, f"{column} differs")
                counts[column] = f"{len(selected)} / {len(failed - selected)}"
        table.append([name, str(len(failed)), counts["path_rules"], counts["scip_before"], counts["scip_guard"],
                      counts["scip_after"], counts["compiler_refs_before"], counts["compiler_refs_after"]])
    print("Recounted the checked-in public benchmark CSV. Cells show selected tests / missed failures.\n")
    print("| Replay | Failures | Paths | SCIP before | SCIP guard | SCIP after | Compiler before | Compiler after |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    for row in table:
        print("| " + " | ".join(row) + " |")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, nargs="?", help="gh run download directory containing run.json")
    parser.add_argument("--tests-csv", type=Path, help="save per-test outcomes and membership in each selection")
    parser.add_argument("--check", action="store_true", help="verify the checked-in regression CSV against the JSON")
    args = parser.parse_args()
    root = args.directory
    if args.check and not (root or args.tests_csv):
        check_published()
        return
    if args.check or not root:
        parser.error("use --check alone or supply an artifact directory")
    run = read(root / "run.json")
    check(run["conclusion"] == "success", root, "expected a successful run")
    urls = {job["name"]: f'{run["url"]}/job/{job["databaseId"]}' for job in run["jobs"]
            if job["conclusion"] == "success"}
    corpus = read(CORPUS)
    cases, histories, rows = [], [], []
    for project in ("crossbeam", "serde-json"):
        profile = corpus[project]
        label = project + "-history"
        histories.append(history(root / label, urls[label], project, profile))
        expected = set(profile["regressions"])
        if "mixed_change" in profile:
            expected.update(case + "-mixed" for case in profile["regressions"])
        for label in sorted(urls):
            if label.startswith(project + "-") and not label.endswith("-history"):
                result = regression(root / label, urls[label], project, profile, run["headSha"], rows)
                case = result["upstream_revision"][:7]
                expected.remove(case + ("-mixed" if "extra_only_failures" in result else ""))
                cases.append(result)
        check(not expected, project, f"missing cases {sorted(expected)}")
    crossbeam, = (case for case in cases if case["project"] == "crossbeam")
    control = target_order(root / "crossbeam-target-order", corpus["crossbeam"]["target_order"], crossbeam)
    if args.tests_csv:
        with args.tests_csv.open("w", encoding="utf-8", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=list(rows[0]), lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)
    print(json.dumps({
        "workflow_run": run["url"], "runner": "ubuntu-24.04 (x64)",
        "test_toolchain": "nightly-2026-06-04", "nextest": "0.9.148",
        "path_rules": "Owner and downstream crates, including optional edges",
        "test_ids_sha256": "SHA-256 of compact UTF-8 JSON of sorted [nextest binary ID, test name] pairs",
        "cases": cases, "history": histories, "target_order_control": control,
    }, indent=2))


if __name__ == "__main__":
    main()
