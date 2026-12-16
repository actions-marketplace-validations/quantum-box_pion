#!/usr/bin/env python3
"""Measure focused feedback and audit two deliberate edits in a private fixture."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time


ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "tests/fixtures/workspace"
INDEX = "target/base.scip"
VERIFY = ["verify", "--base", "HEAD", "--scip", INDEX, "--scip-revision", "base", "--format", "json"]
REUSE = ["--reuse-dir", "target/passes", "--context", "fixture-1"]


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def measure(binary, tree):
    env = dict(os.environ, CARGO_TARGET_DIR=str(tree / "target"), CARGO_NET_OFFLINE="true")
    for var in ("GIT_DIR", "GIT_INDEX_FILE", "GIT_WORK_TREE", "PION_SPACE_SMOKE_HTML"):
        env.pop(var, None)
    events = {}
    pion = [str(binary), "pion"]

    def run(command, label=None, expected=0):
        start = time.monotonic_ns()
        result = subprocess.run(command, cwd=tree, env=env, text=True, capture_output=True, timeout=900)
        elapsed = (time.monotonic_ns() - start) // 1_000_000
        require(result.returncode == expected,
                f"{command} returned {result.returncode}\n{result.stderr[-2000:]}\n{result.stdout[-1000:]}")
        if label:
            events[label] = {"wall_ms": elapsed, "exit": result.returncode}
        return result.stdout

    def verify(label, *args, code=0):
        report = json.loads(run(pion + VERIFY + list(args), label, code))
        row = events[label]
        row["build_packages"] = report["build_packages"]
        row["selected"] = {name: data["selection"] for name, data in report["plan"]["crates"].items()}
        result = report["execution"]
        if result:
            for key in ("complete", "planning_ms", "reused", "first_failure_ms", "audit"):
                row[key] = result[key]
            row["jobs"] = [
                {"kind": job["kind"], "status": value["status"], "elapsed_ms": value["elapsed_ms"],
                 "tests": value["tests"], "failures": value["failures"]}
                for job, value in zip(report["jobs"], result["jobs"])
            ]
        return row

    git = ["git", "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false",
           "-c", "user.name=Pion", "-c", "user.email=fixture@example.invalid"]
    (tree / ".gitignore").write_text("/target/\n", encoding="utf-8")
    run(git + ["init", "-q"])
    run(git + ["add", "--", "."])
    run(git + ["commit", "-qm", "Baseline"])
    token = tree / "core/src/token.rs"
    original = token.read_text(encoding="utf-8")
    require(original.count("self.age > LIMIT") == 1, "fixture changed, review the two edits")

    index = pion + ["index", "--output", INDEX] + REUSE
    run(index, "index")
    require("Reused" in run(index, "restore_index"), "index reuse failed")
    # The initial run uses a distinct Cargo target directory from indexing.
    # A second empty directory serves as the full-suite control.
    env["CARGO_TARGET_DIR"] = str(tree / "target/focused")
    token.write_text(original.replace("self.age > LIMIT", "self.age >= LIMIT"), encoding="utf-8")
    verify("preview")
    test = ["--stage", "test", "--execute"] + REUSE
    cold = verify("focused_clean_target", *test)
    warm = verify("focused_warm_target", "--stage", "test", "--execute")
    cached = verify("focused_reused", *test)
    require(cold["jobs"] and cold["reused"] == warm["reused"] == 0, "invalid first run")
    require(cached["reused"] == len(cold["jobs"]), "expected all focused receipts")
    full = verify("all_stages_and_audit", "--execute", "--audit-full", *REUSE)
    require(full["complete"] and full["audit"]["failed"] == 0, "unexpected fixture failure")

    control = ["cargo", "test", "--workspace", "--locked", "--no-fail-fast"]
    env["CARGO_TARGET_DIR"] = str(tree / "target/control")
    run(control, "full_clean_target")
    run(control, "full_warm_target")

    env["CARGO_TARGET_DIR"] = str(tree / "target/focused")
    token.write_text(original.replace("self.age > LIMIT", "self.age < LIMIT"), encoding="utf-8")
    first = verify("first_failure", *test, "--fail-fast", code=2)
    broken = verify("failing_audit", *test, "--audit-full", code=2)
    require(first["first_failure_ms"] is not None and first["reused"] == 0, "stale pass")
    audit = broken["audit"]
    require(audit["failed"] > 0 and not audit["missed"] and not audit["unverified"],
            f"unaccounted failures: {audit}")
    require(any(job["failures"] for job in broken["jobs"] if job["kind"] == "test"),
            "no focused test failed")
    return {"rustc": run(["rustc", "-V"]).strip(), "cargo": run(["cargo", "-V"]).strip(),
            "rust_analyzer": run(["rust-analyzer", "--version"]).strip(), "events": events}


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--pion", type=Path, default=ROOT / "target/debug/cargo-pion")
    cli.add_argument("--out", type=Path, default=ROOT / "target/pion/feedback.json")
    cli.add_argument("--extra-targets", type=int, default=0,
                     help="Add this many unrelated integration binaries to the disposable fixture")
    args = cli.parse_args()
    if args.extra_targets < 0:
        cli.error("--extra-targets must be non-negative")
    with tempfile.TemporaryDirectory(prefix="pion-feedback-") as tmp:
        tree = Path(tmp).resolve() / "sample"
        shutil.copytree(FIXTURE, tree, ignore=shutil.ignore_patterns("target", ".git"))
        for number in range(args.extra_targets):
            case = tree / "tools/tests" / f"separate_{number}.rs"
            case.write_text("#[test]\nfn independent() { fx_tools::tools(); }\n", encoding="utf-8")
        report = measure(args.pion.resolve(strict=True), tree)
        report["extra_integration_targets"] = args.extra_targets
        observed = report["events"]["failing_audit"]["audit"]["observed"]
        require(observed == 9 + args.extra_targets, f"unexpected full inventory: {observed}")
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(f"Four-package fixture with {args.extra_targets} added integration targets.\n")
    print("| Run | Wall time (ms) | Reused jobs |")
    print("| --- | ---: | ---: |")
    for label, event in report["events"].items():
        print(f"| {label.replace('_', ' ')} | {event['wall_ms']} | {event.get('reused', '—')} |")
    audit = report["events"]["failing_audit"]["audit"]
    print(f"\nThe injected failure affected {audit['failed']} of {audit['observed']} tests.")
    print("The focused run selected every failing test. Timings are individual samples.")


if __name__ == "__main__":
    main()
