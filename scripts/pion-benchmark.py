#!/usr/bin/env python3
"""Compare path rules and Pion against nextest on pinned public workspaces."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET

CORPUS = Path(__file__).resolve().parents[1] / "benchmarks/public/corpus.json"
RECORDS_TOOLCHAIN = "nightly-2026-06-04"


def fingerprint(cases):
    identities = json.dumps(sorted(cases), separators=(",", ":")).encode()
    return hashlib.sha256(identities).hexdigest()


def main():
    corpus = json.loads(CORPUS.read_text())
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", choices=corpus, help="pinned workspace from the public corpus")
    parser.add_argument("repo", type=Path, help="disposable, clean checkout of the workspace")
    parser.add_argument("pion", type=Path, help="path to the cargo-pion executable")
    parser.add_argument("output", type=Path, help="output directory outside the workspace checkout")
    parser.add_argument("mode", choices=["history", "regressions", "timings", "target-order"])
    parser.add_argument(
        "--resume", action="store_true", help="skip finished historical or regression replays"
    )
    parser.add_argument("--case", action="append", help="limit regression replay to these commit prefixes")
    parser.add_argument(
        "--mixed", action="store_true", help="also inject the project's independent regression",
    )
    parser.add_argument(
        "--fixed-head-history", action="store_true",
        help="measure cumulative diffs from each base to the pinned head",
    )
    parser.add_argument(
        "--optional-path-edges", action="store_true",
        help="include declared optional dependencies in the frozen downstream path rule",
    )
    parser.add_argument(
        "--compiler-wrapper", type=Path,
        help="compare compiler references using a matching pion-rustc",
    )
    parser.add_argument(
        "--reuse-scip-from", type=Path, help="reuse indexes from a completed regression replay",
    )
    parser.add_argument("--index-threads", type=int, help="limit rust-analyzer indexing threads")
    parser.add_argument("--build-jobs", type=int, default=8, help="set Cargo's max parallel build jobs")
    parser.add_argument("--test-threads", type=int, default=8, help="set nextest's max parallel tests")
    args = parser.parse_args()
    profile = corpus[args.project]
    if args.resume and args.mode in ("timings", "target-order"):
        parser.error("cold builds require a new output directory")
    if args.mode == "target-order" and (not args.compiler_wrapper or "target_order" not in profile):
        parser.error("target-order requires a configured project and --compiler-wrapper")
    if args.compiler_wrapper and args.mode not in ("regressions", "target-order") and not args.fixed_head_history:
        parser.error("--compiler-wrapper requires regressions, target-order or fixed-head history")
    if args.reuse_scip_from and args.mode != "regressions":
        parser.error("--reuse-scip-from applies to regression replays")
    if args.fixed_head_history and args.mode != "history":
        parser.error("--fixed-head-history applies to historical comparisons")
    if args.index_threads is not None and args.index_threads < 1:
        parser.error("--index-threads must be positive")
    if min(args.build_jobs, args.test_threads) < 1:
        parser.error("--build-jobs and --test-threads must be positive")
    if args.case and (args.mode != "regressions" or set(args.case) - profile["regressions"].keys()):
        parser.error("--case requires regression revisions listed in the project profile")
    if args.mixed and (args.mode != "regressions" or "mixed_change" not in profile):
        parser.error("--mixed requires a project with a configured mixed regression")
    repo = args.repo.resolve()
    output = args.output.resolve()
    if output.is_relative_to(repo):
        parser.error("write benchmark outputs outside the workspace checkout")
    bench = Benchmark(repo, args.pion.resolve(), output, profile)
    bench.env["CARGO_BUILD_JOBS"] = str(args.build_jobs)
    bench.nextest.extend(["--test-threads", str(args.test_threads)])
    bench.optional_path_edges = args.optional_path_edges
    bench.index_threads = args.index_threads
    bench.reuse_scip_from = args.reuse_scip_from.resolve() if args.reuse_scip_from else None
    if args.compiler_wrapper:
        bench.compiler_wrapper = args.compiler_wrapper.resolve()
        bench.env["RUSTUP_TOOLCHAIN"] = RECORDS_TOOLCHAIN
    if bench.git("status", "--porcelain"):
        parser.error("a clean checkout is required")
    branch = bench.git("branch", "--show-current").strip()
    original = bench.git("rev-parse", "HEAD").strip()
    bench.output.mkdir(parents=True, exist_ok=args.resume)
    lockfile = repo / "Cargo.lock"
    if "lock_seed" in profile and not lockfile.exists():
        shutil.copyfile(CORPUS.parent / profile["lock_seed"], lockfile)
    bench.configure_runner()
    bench.resume = args.resume
    try:
        if args.mode == "target-order":
            bench.target_order(profile["target_order"])
            return
        anchor = profile["anchor"]
        bench.git("switch", "--detach", anchor)
        bench.rules = bench.freeze_path_rules()
        bench.save(bench.output / "path-rules.json", bench.rules)
        if args.mode == "history":
            revisions = bench.git(
                "log", f"-{profile['history_count']}", "--first-parent", "--format=%H",
                anchor, "--", "*.rs",
            ).splitlines()
            if len(revisions) != profile["history_count"]:
                raise ValueError("fetch more of the workspace's history")
            for revision in revisions:
                bench.replay(revision, fixed_head=anchor if args.fixed_head_history else None)
        elif args.mode == "regressions":
            compiler_cases = profile.get("compiler_variant_cases") if args.compiler_wrapper else None
            for revision in args.case or compiler_cases or profile["regressions"]:
                bench.replay(
                    revision, regression=profile["regressions"][revision],
                    extra=profile["mixed_change"] if args.mixed else None,
                )
        else:
            bench.time_runs()
    finally:
        if branch:
            bench.git("switch", branch)
        else:
            bench.git("switch", "--detach", original)


class Benchmark:
    def __init__(self, repo, pion, output, profile):
        self.repo = repo
        self.pion = [str(pion), "pion"]
        self.output = output
        self.profile = profile
        self.optional_path_edges = False
        self.index_threads = None
        self.reuse_scip_from = None
        self.fixed_inventory = None
        self.fixed_compiler_records = None
        self.compiler_wrapper = None
        self.locked = ["--locked"] if profile["locked"] else []
        self.workspace_args = ["--workspace"]
        for package in profile.get("exclude", []):
            self.workspace_args.extend(["--exclude", package])
        self.env = {
            **os.environ, "RUSTUP_TOOLCHAIN": "1.99.1", "RUSTC_WRAPPER": "",
            "CARGO_PROFILE_DEV_DEBUG": "0", "CARGO_PROFILE_TEST_DEBUG": "0",
            "CARGO_INCREMENTAL": "1", "CARGO_BUILD_JOBS": "8",
        }
        self.env.pop("RUSTC_WORKSPACE_WRAPPER", None)
        self.env["CARGO_TARGET_DIR"] = str(output / "target")
        self.features = []
        self.nextest = [
            "cargo", "nextest", "run", *self.locked, "--no-fail-fast",
            "--no-tests", "pass", "--user-config-file", "none",
            "--status-level", "fail", "--final-status-level", "fail",
        ]

    def configure_runner(self):
        # Ripgrep's ignore tests otherwise share temporary paths across nextest processes.
        if not self.profile.get("isolate_test_tmp", False):
            return
        runner = self.output / "run-test.sh"
        runner.write_text(
            'export TMPDIR="$PION_BENCH_TEST_TMP/${NEXTEST_TEST_GLOBAL_SLOT:-0}"\n'
            'exec "$@"\n'
        )
        slots = self.output / "tmp"
        for slot in range(16):
            (slots / str(slot)).mkdir(parents=True, exist_ok=True)
        self.env["PION_BENCH_TEST_TMP"] = str(slots)
        self.nextest.extend([
            "--config", 'target."cfg(all())".runner=' + json.dumps(["/bin/sh", str(runner)]),
        ])

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.repo, text=True)

    def run(self, args, log, *, stdout=None, accepted=(0,), env=None):
        started = time.perf_counter()
        env = self.env if env is None else env
        with log.open("w") as stream:
            if stdout is None:
                process = subprocess.run(args, cwd=self.repo, env=env, stdout=stream, stderr=stream)
            else:
                with stdout.open("w") as result:
                    process = subprocess.run(args, cwd=self.repo, env=env, stdout=result, stderr=stream)
        seconds = time.perf_counter() - started
        if process.returncode not in accepted:
            raise RuntimeError(f"{args} returned {process.returncode}; see {log}")
        return seconds, process.returncode

    @staticmethod
    def save(path, data):
        path.write_text(json.dumps(data, indent=2) + "\n")

    def workspace_packages(self):
        metadata = subprocess.check_output(
            ["cargo", "metadata", *self.locked, "--no-deps", "--format-version=1"],
            cwd=self.repo, env=self.env, text=True,
        )
        return {package["name"]: package for package in json.loads(metadata)["packages"]}

    def freeze_path_rules(self):
        members = self.workspace_packages()
        direct = {name: set() for name in members}
        dev = {name: set() for name in members}
        for name, package in members.items():
            for dependency in package["dependencies"]:
                if dependency["name"] in members and (self.optional_path_edges or not dependency["optional"]):
                    edges = dev if dependency["kind"] == "dev" else direct
                    edges[name].add(dependency["name"])

        def follows(dependencies):
            reached = set()
            while dependencies:
                dependency = dependencies.pop()
                if dependency not in reached:
                    reached.add(dependency)
                    dependencies.extend(direct[dependency] - reached)
            return reached

        affected = {name: {name} for name in members}
        for owner in members:
            for dependency in follows(list(direct[owner] | dev[owner])):
                affected[dependency].add(owner)
        prefixes = {
            str(Path(package["manifest_path"]).parent.relative_to(self.repo)) + "/": name
            for name, package in members.items()
            if Path(package["manifest_path"]).parent != self.repo
        }
        prefixes.update(self.profile["root_paths"])
        return {
            "prefixes": prefixes,
            "downstream": {name: sorted(owners) for name, owners in affected.items()},
        }

    def path_packages(self, changed):
        owners = set()
        all_packages = set(self.rules["downstream"])
        for path in changed:
            matches = [name for prefix, name in self.rules["prefixes"].items() if path.startswith(prefix)]
            if matches:
                owners.update(matches)
            elif path.endswith((".md", ".adoc")) or path in {"COPYING", "UNLICENSE", "LICENSE-MIT"}:
                continue
            else:
                return all_packages, all_packages
        downstream = {consumer for owner in owners for consumer in self.rules["downstream"][owner]}
        return owners, downstream

    def prepare(self, directory, base, *, head=None, shared_index=None, patch_hash=None):
        listed = directory / "changed-paths.txt"
        start = time.perf_counter()
        changed = self.git("diff", "--name-only", "--no-renames", base, "--").splitlines()
        owners, downstream = self.path_packages(changed)
        path_seconds = time.perf_counter() - start
        listed.write_text("\n".join(changed) + "\n")
        if shared_index:
            shared_index.parent.mkdir(exist_ok=True)
        index = shared_index or directory / "index.scip"
        if shared_index and shared_index.is_file():
            index_seconds = None
        elif self.reuse_scip_from:
            donor = self.reuse_scip_from / directory.name
            report = json.loads((donor / "summary.json").read_text())
            if (
                report["head"] != base or report["changed_paths"] != changed
                or report.get("features", []) != self.features
                or report.get("source_patch_sha256") != patch_hash
            ):
                raise ValueError(f"SCIP replay snapshot differs from {donor}")
            index = donor / "index.scip"
            index_seconds = None
        else:
            index_seconds = self.build_index(index)
        common = self.pion + ["plan", "--base", base, "--format", "json"]
        if head:
            common.extend(["--head", head])
        graph = directory / "cargo_graph.json"
        scip = directory / "scip.json"
        graph_seconds, _ = self.run(common, directory / "cargo_graph.log", stdout=graph)
        scip_seconds, _ = self.run(common + ["--scip", str(index)], directory / "scip.log", stdout=scip)
        plans = {"cargo_graph": graph, "scip": scip}
        durations = {
            "index": index_seconds, "path": path_seconds,
            "cargo_graph_plan": graph_seconds, "scip_plan": scip_seconds,
        }
        return owners, downstream, plans, durations, index

    def build_index(self, index):
        if self.features or self.index_threads:
            command = ["rust-analyzer", "scip", str(self.repo), "--output", str(index)]
            if self.features:
                config = index.parent / "rust-analyzer.json"
                self.save(config, {"cargo": {"features": self.features}})
                command.extend(["--config-path", str(config)])
            if self.index_threads:
                command.extend(["--num-threads", str(self.index_threads)])
        else:
            command = self.pion + ["index", "--output", str(index)]
        seconds, _ = self.run(command, index.with_suffix(".build.log"))
        return seconds

    def base_index_plan(self, directory, base, head):
        index = directory / "base.scip"
        self.git("switch", "--detach", base)
        try:
            index_seconds = self.build_index(index)
        finally:
            self.git("switch", "--detach", head)
        plan = directory / "scip_base.json"
        plan_seconds, _ = self.run(
            self.pion + [
                "plan", "--base", base, "--head", head, "--scip", str(index),
                "--scip-revision", "base", "--format", "json",
            ],
            directory / "scip-base-plan.log", stdout=plan,
        )
        return plan, {
            "base_index": index_seconds, "scip_base_plan": plan_seconds,
            "base_index_size_bytes": index.stat().st_size,
        }

    def record_compiler_references(self, directory, *, compare_plain_check):
        scratch = Path(tempfile.mkdtemp(prefix="compiler-check-", dir=directory))
        refs = scratch / "references"
        refs.mkdir()
        command = ["cargo", "check", *self.locked, *self.workspace_args, "--all-targets"]
        if self.features:
            command.extend(["--features", ",".join(self.features)])
        plain_seconds = None
        if compare_plain_check:
            plain_seconds, _ = self.run(
                command + ["--target-dir", str(scratch / "plain-target")],
                directory / "plain-check.log",
            )
        record_seconds, _ = self.run(
            command + ["--target-dir", str(scratch / "record-target")],
            directory / "record-check.log",
            env={
                **self.env,
                "RUSTC_WORKSPACE_WRAPPER": str(self.compiler_wrapper),
                "PION_REFS_DIR": str(refs),
            },
        )
        records = list(refs.glob("*.json"))
        if not records:
            raise ValueError(f"compiler wrapper produced no references in {refs}")
        return refs, {
            "plain_check": plain_seconds,
            "record_check": record_seconds,
            "record_files": len(records),
            "failed_records": len(list(refs.glob("*.failed"))),
            "record_bytes": sum(record.stat().st_size for record in records),
        }

    def compiler_plan(self, directory, base, *, head=None, reuse_records=False):
        reused = reuse_records and self.fixed_compiler_records is not None
        if reused:
            refs, metrics = self.fixed_compiler_records
            metrics = {**metrics, "record_check": None}
        else:
            refs, metrics = self.record_compiler_references(directory, compare_plain_check=not reuse_records)
            if reuse_records:
                self.fixed_compiler_records = (refs, metrics.copy())
        command = self.pion + ["plan", "--base", base, "--refs", str(refs), "--format", "json"]
        if head:
            command.extend(["--head", head])
        plan = directory / "compiler_refs.json"
        seconds, _ = self.run(command, directory / "compiler-plan.log", stdout=plan)
        return plan, {**metrics, "compiler_plan": seconds}

    def test(self, directory, label, packages=None, filterset=None, *, target=None):
        if packages == set():
            return {}, 0.0
        if packages is not None and self.profile.get("workspace_filters"):
            packages_filter = " | ".join(f"package(={name})" for name in sorted(packages))
            filterset = f"({packages_filter}) & ({filterset})" if filterset else packages_filter
            packages = None
        config = directory / f"{label}.toml"
        junit = directory / f"{label}.xml"
        self.save_config(config, junit)
        junit.unlink(missing_ok=True)
        command = self.nextest + ["--config-file", str(config), "--profile", "bench"]
        if target is not None:
            command.extend(["--target-dir", str(target)])
        features = [
            feature for feature in self.features
            if packages is None or feature.split("/", 1)[0] in packages
        ]
        if features:
            command.extend(["--features", ",".join(features)])
        if packages is None:
            command.extend(self.workspace_args)
        else:
            members = self.workspace_packages()
            for package in sorted(packages):
                command.extend(["-p", members[package]["id"]])
        if filterset:
            command.extend(["-E", filterset])
        seconds, status = self.run(command, directory / f"{label}.log", accepted=(0, 4, 100))
        if not junit.exists() and status in (0, 4) and filterset:
            return {}, seconds
        cases = {}
        for case in ET.parse(junit).iter("testcase"):
            if case.find("skipped") is not None:
                continue
            key = (case.attrib["classname"], case.attrib["name"])
            if key in cases:
                raise ValueError(f"duplicate testcase: {key}")
            cases[key] = case.find("failure") is not None or case.find("error") is not None
        if (status == 100) != any(cases.values()):
            raise ValueError(f"nextest and JUnit disagree for {label}")
        return cases, seconds

    @staticmethod
    def save_config(config, junit):
        config.write_text("[profile.bench.junit]\npath = " + json.dumps(str(junit)) + "\n")

    def inventory(self, directory, label, filterset=None):
        output = directory / f"{label}-inventory.json"
        command = [
            "cargo", "nextest", "list", *self.locked, *self.workspace_args,
            "--message-format", "json", "--user-config-file", "none",
        ]
        if filterset:
            command.extend(["-E", filterset])
        self.run(command, directory / f"{label}-inventory.log", stdout=output)
        suites = json.loads(output.read_text())["rust-suites"]
        return {
            (binary_id, name): False
            for binary_id, suite in suites.items()
            for name, case in suite.get("testcases", {}).items()
            if case["kind"] == "test" and not case["ignored"]
            and case["filter-match"]["status"] == "matches"
        }

    def listed_selection(self, directory, label, full, packages, expression):
        if expression:
            listed = self.inventory(directory, label, expression)
            return {key: full[key] for key in listed}
        return {
            key: failed for key, failed in full.items()
            if key[0].split("::", 1)[0] in packages
        }

    def audit(self, directory, label, plan, junit):
        report = directory / f"{label}-audit.json"
        self.run(
            self.pion + ["audit", "--plan", str(plan), "--junit", str(junit), "--format", "json"],
            directory / f"{label}-audit.log", stdout=report, accepted=(0, 1),
        )
        return json.loads(report.read_text())

    def render(self, directory, mode, plan):
        filter_file = directory / f"{mode}-filter.txt"
        self.run(
            self.pion + ["render", "--plan", str(plan), "--format", "nextest"],
            directory / f"{mode}-render.log", stdout=filter_file,
        )
        return filter_file.read_text().strip()

    def selection(self, directory, owners, downstream, plans):
        selection = {"full": (None, None), "owner_only": (owners, None), "path_rules": (downstream, None)}
        for mode, plan in plans.items():
            packages = set(json.loads(plan.read_text())["crates"])
            selection[mode] = (packages, self.render(directory, mode, plan))
        return selection

    @staticmethod
    def retain_integration_tests(selection):
        scip_packages, expression = selection["scip"]
        graph_packages, _ = selection["cargo_graph"]
        if not graph_packages:
            return scip_packages, expression
        protected_packages = " | ".join(f"package(={name})" for name in sorted(graph_packages))
        protected = f"kind(test) & ({protected_packages})"
        filterset = f"({expression}) | ({protected})" if scip_packages else protected
        return scip_packages | graph_packages, filterset

    def restore_production(self, parent, paths, *, retain_inline_tests):
        for name in paths:
            if not retain_inline_tests:
                self.git("restore", f"--source={parent}", "--", name)
                continue
            path = self.repo / name
            marker = "\n#[cfg(test)]\nmod tests {"
            production, separator, _ = self.git("show", f"{parent}:{name}").partition(marker)
            _, fixed_separator, tests = path.read_text().partition(marker)
            if not separator or not fixed_separator:
                raise ValueError(f"missing inline test module: {name}")
            path.write_text(production + marker + tests)

    def reintroduce_regression(self, parent, case):
        paths = case["paths"]
        if "inverse_patch" in case:
            patch = CORPUS.parent / case["inverse_patch"]
            touched = self.git("apply", "--numstat", str(patch)).splitlines()
            if {entry.split("\t")[-1] for entry in touched} != set(paths):
                raise ValueError(f"inverse patch touches unexpected paths: {patch}")
            self.git("apply", str(patch))
        else:
            self.restore_production(parent, paths, retain_inline_tests=case.get("keep_inline_tests", False))

    def target_order(self, case):
        """Compile a real integration test and namesake bench in both orders."""
        head, package, target = case["revision"], case["package"], case["target"]
        self.git("switch", "--detach", head)
        self.features = case["features"]
        self.workspace_args = ["-p", package, "--test", target]
        clean, _ = self.test(self.output, "fixed")
        if not clean or any(clean.values()):
            raise ValueError("target-order fixed control failed")
        try:
            self.reintroduce_regression(head, case)
            diff = self.git("diff", "--no-ext-diff", "--no-color", "--full-index", head, "--")
            full, _ = self.test(self.output, "full")
            expected = {(f"{package}::{target}", name) for name in case["expected_failures"]}
            if clean.keys() != full.keys() or {k for k, bad in full.items() if bad} != expected:
                raise ValueError("target-order injected failure set differs")
            orders = {}
            for first, last in (("test", "bench"), ("bench", "test")):
                folder = self.output / f"{first}-first"
                refs = folder / "references"
                refs.mkdir(parents=True)
                for kind in (first, last):
                    self.run(
                        ["cargo", "check", "--locked", "-p", package, "--features", ",".join(self.features),
                         "--" + kind, target, "--target-dir", str(folder / "target")],
                        folder / f"{kind}.log",
                        env={**self.env, "RUSTC_WORKSPACE_WRAPPER": str(self.compiler_wrapper),
                             "PION_REFS_DIR": str(refs)},
                    )
                records = list(refs.glob(f"{target}*.test.json"))
                if not records or any(refs.glob("*.failed")):
                    raise ValueError(f"missing or failed target records in {refs}")
                plan = folder / "plan.json"
                self.run(self.pion + ["plan", "--base", head, "--refs", str(refs), "--format", "json"],
                         folder / "plan.log", stdout=plan)
                expression = self.render(folder, "selected", plan)
                selected, _ = self.test(folder, "selected", filterset=expression or "none()")
                audit = self.audit(folder, "selected", plan, self.output / "full.xml")
                missed = sorted(expected - selected.keys())
                if (any(full.get(k) != v for k, v in selected.items()) or
                        audit["selected"] != len(selected) or len(audit["missed"]) != len(missed)):
                    raise ValueError(f"target-order execution disagrees with audit in {folder}")
                orders[first + "_first"] = {
                    "selected": len(selected), "missed_failures": missed,
                    "test_ids_sha256": fingerprint(selected), "target_records": len(records),
                }
            self.save(self.output / "order.json", {
                "head": head, "source_patch_sha256": hashlib.sha256(diff.encode()).hexdigest(),
                "full": len(full), "test_ids_sha256": fingerprint(full), "failures": sorted(expected),
                "orders": orders,
            })
        finally:
            self.git("restore", "--source=HEAD", "--", *case["paths"])

    def replay(self, revision, *, regression=None, fixed_head=None, extra=None):
        edits = [edit for edit in (regression, extra) if edit]
        restore = [path for edit in edits for path in edit["paths"]]
        self.git("switch", "--detach", fixed_head or revision)
        head = self.git("rev-parse", "HEAD").strip()
        parent = self.git("rev-parse", f"{revision}^1").strip()
        directory = self.output / (revision[:7] + ("-mixed" if extra else ""))
        if self.resume and (directory / "summary.json").exists():
            return
        directory.mkdir(exist_ok=self.resume)
        self.features = [] if regression is None else regression.get("features", [])
        expected = None if regression is None else regression.get("expected_failures")
        if expected is not None:
            expected = {tuple(case) for case in expected}
        if extra:
            isolated = {tuple(case) for case in extra["expected_failures"]}
            if not expected or not isolated or expected & isolated or len(set(restore)) != len(restore):
                raise ValueError("mixed regressions require disjoint paths and failing tests")
            expected.update(isolated)
        verify_by_inventory = bool(regression and regression.get("verify_by_inventory"))
        print(f"Replaying {head[:7]} ({'regression' if restore else 'historical'})", flush=True)
        if restore:
            clean, _ = self.test(directory, "fixed-positive-control")
            if not clean or any(clean.values()):
                raise ValueError(f"regression positive control failed: {head}")
            if expected is not None and not expected <= clean.keys():
                raise ValueError(f"expected test is absent from the positive control: {head}")
        try:
            if extra:
                self.reintroduce_regression(parent, extra)
                control, _ = self.test(directory, "extra-only-control")
                if control.keys() != clean.keys() or {k for k, bad in control.items() if bad} != isolated:
                    raise ValueError(f"independent change failed its isolation check: {head}")
            if regression:
                self.reintroduce_regression(parent, regression)
            patch_hash = None
            if restore:
                diff = self.git("diff", "--no-ext-diff", "--no-color", "--full-index", head, "--")
                patch_hash = hashlib.sha256(diff.encode()).hexdigest()
            base = head if restore else parent
            shared_index = self.output / fixed_head[:7] / "index.scip" if fixed_head else None
            owners, downstream, plans, durations, index = self.prepare(
                directory, base, head=None if restore else head, shared_index=shared_index, patch_hash=patch_hash,
            )
            compiler_metrics = None
            if self.compiler_wrapper:
                plans["compiler_refs"], compiler_metrics = self.compiler_plan(
                    directory, base, head=None if restore else head, reuse_records=fixed_head is not None,
                )
            full_run = bool(restore) or self.profile["history_runs_full_suite"]
            full_junit = directory / "full.xml"
            if fixed_head and self.fixed_inventory is not None:
                full, full_junit = self.fixed_inventory
                full_seconds = None
            elif full_run:
                full, full_seconds = self.test(directory, "full")
            else:
                full, full_seconds = self.inventory(directory, "full"), None
            if not full:
                raise ValueError(f"full run did not produce a test inventory: {head}")
            if expected is not None:
                actual = {key for key, failed in full.items() if failed}
                if actual != expected or full.keys() != clean.keys():
                    raise ValueError(f"regression outcome differs from the expected failures: {sorted(actual)}")
            if fixed_head:
                self.fixed_inventory = (full, full_junit)
            selection = self.selection(directory, owners, downstream, plans)
            if self.compiler_wrapper:
                selection["scip_with_integration"] = self.retain_integration_tests(selection)
            methods = {}
            for label, (packages, expression) in selection.items():
                if label == "full":
                    cases, seconds = full, full_seconds
                elif restore and not verify_by_inventory:
                    cases, seconds = self.test(directory, label, packages, expression)
                else:
                    cases = self.listed_selection(directory, label, full, packages, expression)
                    seconds = None
                    # Recheck narrowed reference selections directly, without
                    # rerunning identical copies of the whole Crossbeam suite.
                    if restore and label in ("scip", "compiler_refs") and 0 < len(cases) < len(full):
                        rerun, seconds = self.test(directory, label, packages, expression)
                        if rerun != cases:
                            raise ValueError(f"nextest list and selected run disagree: {label}")
                if set(cases) - set(full):
                    raise ValueError(f"selected run produced tests absent from full: {label}")
                if expected is not None and any(failed != full[key] for key, failed in cases.items()):
                    raise ValueError(f"selected tests changed outcome since the full run: {label}")
                if full_run and label in plans:
                    audit = self.audit(directory, label, plans[label], full_junit)
                    if audit["observed"] != len(full) or audit["failed"] != sum(full.values()):
                        raise ValueError(f"audit did not read all full outcomes: {label}")
                    if audit["selected"] != len(cases):
                        if self.profile.get("workspace_filters"):
                            raise ValueError(f"plan audit and actual nextest selection disagree: {label}")
                        (directory / f"{label}-count-mismatch.txt").write_text(
                            f"Plan audit selected {audit['selected']}, actual nextest ran {len(cases)} tests.\n"
                        )
                methods[label] = {
                    "selected": len(cases),
                    "missed_failures": [
                        list(key) for key, failed in full.items() if failed and not cases.get(key, False)
                    ] if full_run else None,
                    "seconds": seconds,
                    "test_ids_sha256": fingerprint(cases),
                }
                if restore:
                    methods[label]["executed"] = bool(cases) and seconds is not None
            report = {
                "head": head, "base": base,
                "title": self.git("log", "-1", "--format=%s", revision).strip(),
                "sample_revision": revision if fixed_head else head,
                "reverted_paths": list(restore),
                "features": self.features,
                "changed_paths": (directory / "changed-paths.txt").read_text().splitlines(),
                "observed_by": "junit" if full_run else "nextest-list",
                "selection_evidence": (
                    "nextest-list" if not restore else "nextest-list-and-reruns" if verify_by_inventory else "executed"
                ),
                "failures": sum(full.values()) if full_run else None,
                "seconds": durations, "methods": methods,
            }
            if restore:
                report["source_patch_sha256"] = patch_hash
                digest = hashlib.sha256()
                with index.open("rb") as stream:
                    for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                        digest.update(chunk)
                report["scip_index_sha256"] = digest.hexdigest()
            if extra:
                report["additional_patch"] = extra["inverse_patch"]
                report["extra_only_failures"] = sorted(isolated)
            if compiler_metrics:
                report["toolchain"] = self.env["RUSTUP_TOOLCHAIN"]
                report["compiler_recording"] = compiler_metrics
                if expected is not None:
                    report["expected_failures"] = sorted(expected)
                if regression and "inverse_patch" in regression:
                    report["inverse_patch"] = regression["inverse_patch"]
            self.save(directory / "summary.json", report)
            print(head[:7], {key: item["selected"] for key, item in methods.items()}, flush=True)
            if full_run:
                print(f"  failures in full run: {report['failures']}", flush=True)
        finally:
            if restore:
                self.git("restore", "--source=HEAD", "--", *restore)
            self.features = []

    def time_runs(self):
        for revision in self.profile["timings"]:
            self.git("switch", "--detach", revision)
            directory = self.output / revision
            directory.mkdir()
            head = self.git("rev-parse", "HEAD").strip()
            base = self.git("rev-parse", "HEAD^1").strip()
            owners, downstream, plans, durations, _ = self.prepare(directory, base, head=head)
            if self.profile.get("compare_base_index", False):
                plans["scip_base"], base_metrics = self.base_index_plan(directory, base, head)
                durations.update(base_metrics)
            selection = self.selection(directory, owners, downstream, plans)
            methods = ("full", "path_rules", "scip")
            if "scip_base" in plans:
                methods += ("scip_base",)
            warm = {mode: [] for mode in methods}
            cold = {mode: [] for mode in methods}
            warm_cases = {}
            for mode in methods:
                self.test(directory, f"prime-{mode}", *selection[mode])
            for iteration in range(3):
                order = methods[iteration:] + methods[:iteration]
                for mode in order:
                    cases, seconds = self.test(directory, f"warm-{mode}-{iteration}", *selection[mode])
                    warm[mode].append({"seconds": seconds, "count": len(cases), "failed": sum(cases.values())})
                    if set(cases) != warm_cases.setdefault(mode, set(cases)):
                        raise ValueError(f"selected test identities changed between runs: {mode}")
                for mode in order if iteration == 0 else ():
                    target = directory / f"cold-{mode}-{iteration}-target"
                    cases, seconds = self.test(
                        directory, f"cold-{mode}-{iteration}", *selection[mode], target=target,
                    )
                    cold[mode].append({"seconds": seconds, "count": len(cases), "failed": sum(cases.values())})
                print(revision, "timing round", iteration + 1, flush=True)
            report = {
                "head": head,
                "base": base,
                "selector_seconds": durations,
                "index_size_bytes": (directory / "index.scip").stat().st_size,
                "warm": warm, "cold": cold,
            }
            if "scip_base" in warm_cases:
                from_head = warm_cases["scip"]
                from_base = warm_cases["scip_base"]
                report["base_index_overlap"] = {
                    "shared": len(from_head & from_base),
                    "only_head": len(from_head - from_base),
                    "only_base": len(from_base - from_head),
                }
            self.save(directory / "timings.json", report)


if __name__ == "__main__":
    main()
