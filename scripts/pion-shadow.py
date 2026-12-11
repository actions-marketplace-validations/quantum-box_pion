#!/usr/bin/env python3
"""Compare a Pion test plan with a full nextest run at the same revision."""

import argparse
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET


def run(command, *, output=None, exit_codes=(0,), env=None):
    print("+", shlex.join(command), file=sys.stderr, flush=True)
    started = time.monotonic()
    if output is None:
        process = subprocess.run(command, stdout=sys.stderr, check=False, env=env)
    else:
        with output.open("w", encoding="utf-8") as stream:
            process = subprocess.run(command, stdout=stream, check=False, env=env)
    seconds = round(time.monotonic() - started, 3)
    if process.returncode not in exit_codes:
        raise subprocess.CalledProcessError(process.returncode, command)
    return seconds


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def audit(pion, plan, junit, result):
    run(
        pion + ["audit", "--plan", str(plan), "--junit", str(junit), "--format", "json"],
        output=result,
        exit_codes=(0, 1),
    )
    report = read_json(result)
    cases = ET.parse(junit).getroot().findall(".//testcase")
    failures = sum(
        case.find("failure") is not None or case.find("error") is not None
        for case in cases
    )
    if report["observed"] != len(cases) or report["failed"] != failures:
        raise ValueError(f"audit could not read all outcomes from {junit}")
    return report


def compare(args, output, scratch):
    pion = [args.pion, "pion"]
    base = subprocess.check_output(
        ["git", "rev-parse", "--verify", f"{args.base}^{{commit}}"], text=True
    ).strip()
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    if subprocess.check_output(["git", "status", "--porcelain", "--untracked-files=no"]):
        raise ValueError("check out the revision to measure with tracked files clean")
    plan = output / "plan.json"
    index = scratch / "index.scip"
    seconds = {}
    seconds["index"] = run(pion + ["index", "--output", str(index)])
    seconds["plan"] = run(
        pion + ["plan", "--base", base, "--head", head, "--scip", str(index), "--format", "json"],
        output=plan,
    )

    plan_data = read_json(plan)
    features = sorted(
        f"{name}/{feature}"
        for name, crate in plan_data["crates"].items()
        for feature in crate.get("features", [])
    )
    config = scratch / "nextest.toml"
    config.write_text(
        "".join(
            f"[profile.pion-shadow-{name}.junit]\n"
            f"path = {json.dumps(str(output / (name + '.xml')), ensure_ascii=False)}\n"
            for name in ("full", "selected")
        ),
        encoding="utf-8",
    )
    nextest = [
        "cargo", "nextest", "run", "--locked", "--no-fail-fast",
        "--config-file", str(config), "--user-config-file", "none",
    ]
    if features:
        nextest += ["--features", ",".join(features)]

    test_env = os.environ.copy()
    test_env.pop("PION_NARROWING_FIXTURE_INDEX", None)
    if args.fixture_manifest:
        fixture_index = scratch / "fixture.scip"
        seconds["fixture_index"] = run(
            pion + [
                "index", "--manifest-path", args.fixture_manifest,
                "--output", str(fixture_index),
            ],
        )
        test_env["PION_NARROWING_FIXTURE_INDEX"] = str(fixture_index)

    seconds["full"] = run(
        nextest + [
            "--workspace", "--profile", "pion-shadow-full",
            "--target-dir", str(scratch / "full-target"),
        ],
        exit_codes=(0, 100),
        env=test_env,
    )
    full = audit(pion, plan, output / "full.xml", output / "audit.json")
    if full["observed"] == 0:
        raise ValueError("the full run did not report any tests")

    seconds["selected"] = 0
    actual_selected = 0
    selected_failures = 0
    if plan_data["crates"]:
        filter_file = scratch / "filter.txt"
        run(pion + ["render", "--plan", str(plan), "--format", "nextest"], output=filter_file)
        filterset = filter_file.read_text(encoding="utf-8").strip()
        packages = [arg for name in plan_data["crates"] for arg in ("--package", name)]
        seconds["selected"] = run(
            nextest + packages + [
                "--profile", "pion-shadow-selected", "--no-tests", "pass",
                "--target-dir", str(scratch / "selected-target"), "-E", filterset,
            ],
            exit_codes=(0, 100),
            env=test_env,
        )
        if (output / "selected.xml").is_file():
            selected_run = audit(
                pion, plan, output / "selected.xml", output / "selected-audit.json",
            )
            actual_selected = selected_run["observed"]
            selected_failures = selected_run["failed"]

    measured = {
        "base": base,
        "head": head,
        "features": features,
        "test_outcomes": full,
        "selected_run_outcomes": actual_selected,
        "selected_run_failures": selected_failures,
        "seconds": seconds,
        "full_minus_selector_and_selected_seconds": round(
            seconds["full"] - seconds["index"] - seconds["plan"] - seconds["selected"], 3
        ),
    }
    (output / "measurements.json").write_text(
        json.dumps(measured, indent=2) + "\n", encoding="utf-8"
    )
    print(
        "### Pion shadow comparison\n\n"
        f"- Revision range: `{base[:12]}..{head[:12]}`\n"
        f"- Full suite: {full['observed']} tests in {seconds['full']:.3f} s\n"
        f"- Selected suite: {actual_selected} tests in {seconds['selected']:.3f} s\n"
        f"- Index and plan: {seconds['index'] + seconds['plan']:.3f} s\n"
        f"- Failures missed: {len(full['missed'])} of {full['failed']} observed failures\n"
        f"- Full minus index, plan, and selected run: "
        f"{measured['full_minus_selector_and_selected_seconds']:+.3f} s\n"
    )
    if actual_selected != full["selected"]:
        raise ValueError(
            f"selected run reported {actual_selected} tests, expected {full['selected']}"
        )
    return int(bool(full["missed"]))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True)
    parser.add_argument("--out", type=Path, required=True, help="a new report directory")
    parser.add_argument("--pion", default="cargo-pion", help="path to the Pion executable")
    parser.add_argument(
        "--fixture-manifest", help="prebuild Pion's Rust test fixture index from this Cargo.toml",
    )
    args = parser.parse_args()
    output = args.out.resolve()
    output.mkdir(parents=True)
    with tempfile.TemporaryDirectory(prefix="pion-shadow-") as scratch:
        return compare(args, output, Path(scratch))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, ET.ParseError, subprocess.CalledProcessError) as error:
        print(f"pion shadow: {error}", file=sys.stderr)
        sys.exit(2)
