"""Regression tests for skipping an identical shadow run."""
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("shadow", Path(__file__).with_name("pion-shadow.py"))
shadow = importlib.util.module_from_spec(spec)
spec.loader.exec_module(shadow)

FULL = """<testsuites>
  <testcase classname="sample::alpha" name="same"/>
  <testcase classname="sample::beta" name="same"/>
</testsuites>"""
METADATA = {"workspace_members": ["id"], "packages": [{"id": "id", "name": "sample"}]}


class ShadowTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.plan = {"crates": {"sample": {"selection": "all"}}}
        self.filter = "package(=sample)"
        self.args = SimpleNamespace(base="main", pion="cargo-pion",
                                    fixture_manifest=None, skip_identical=True)
        self.runs = []
        self.selected = FULL
        self.failed = 0
        self.status = 0

    def test_matching_counts_do_not_establish_equal_scope(self):
        self.assertTrue(shadow.covers_workspace(self.plan, self.filter, METADATA))
        self.assertFalse(shadow.covers_workspace(self.plan, "all()", METADATA))
        larger = {**METADATA, "workspace_members": ["id", "extra"]}
        self.assertFalse(shadow.covers_workspace(self.plan, self.filter, larger))
        self.plan["crates"]["sample"]["selection"] = {"tests": ["same"]}
        self.assertFalse(shadow.covers_workspace(self.plan, self.filter, METADATA))

    def test_target_selection_uses_binary_and_preserves_multiplicity(self):
        report = self.root / "junit.xml"
        report.write_text(FULL.replace("</testsuites>",
                           '<testcase classname="sample::beta" name="same"/></testsuites>'))
        self.plan["crates"]["sample"]["selection"] = {"targets": {"integration": ["beta"]}}
        self.assertEqual(shadow.inventory(report, self.plan), {("sample::beta", "same"): 2})

    def compare(self):
        def command(cmd, **_):
            if cmd[:2] == ["git", "status"]:
                return b""
            if cmd[:2] == ["cargo", "metadata"]:
                return json.dumps(METADATA)
            return "0123456789abcdef"

        def invoke(cmd, *, output=None, **_):
            if "plan" in cmd:
                output.write_text(json.dumps(self.plan))
            if "render" in cmd:
                output.write_text(self.filter)
            if "nextest" in cmd and "run" in cmd:
                profile = cmd[cmd.index("--profile") + 1]
                self.runs.append(profile)
                name = "full" if profile.endswith("-full") else "selected"
                (self.root / f"{name}.xml").write_text(FULL if name == "full" else self.selected)
            return 1.0, self.status if "nextest" in cmd else 0

        audit = {"observed": 2, "selected": 2, "failed": self.failed, "missed": []}
        with patch.object(shadow.subprocess, "check_output", command), \
                patch.object(shadow, "run", invoke), \
                patch.object(shadow, "audit", return_value=audit), \
                contextlib.redirect_stdout(io.StringIO()):
            shadow.compare(self.args, self.root, self.root)
        return shadow.read_json(self.root / "measurements.json")

    def test_only_pure_target_plans_get_cargo_target_flags(self):
        scope = {"integration": ["alpha", "beta"]}
        self.plan["crates"]["sample"]["selection"] = {"targets": scope}
        base = ["--package", "sample"]
        self.assertEqual(shadow.build_selection(self.plan),
                         base + ["--test", "alpha", "--test", "beta"])
        scope["tests"] = ["other"]
        self.assertEqual(shadow.build_selection(self.plan), base)
        del scope["tests"]
        self.plan["crates"]["another"] = {"selection": "all"}
        self.assertNotIn("--test", shadow.build_selection(self.plan))

    def test_uncovered_files_or_failures_require_an_independent_run(self):
        self.plan["uncovered"] = ["unknown"]
        self.assertEqual(self.compare()["selected_run"], "measured")
        del self.plan["uncovered"]
        self.failed = 1
        self.status = 100
        self.assertEqual(self.compare()["selected_run"], "measured")

    def test_failed_command_without_a_recorded_failure_is_inconclusive(self):
        self.status = 100
        with self.assertRaisesRegex(ValueError, "without a matching JUnit failure"):
            self.compare()

    def test_omitted_run_has_no_timing_or_pass(self):
        measured = self.compare()
        self.assertEqual(self.runs, ["pion-shadow-full"])
        self.assertEqual(measured["selected_run"], "identical_scope")
        self.assertIsNone(measured["seconds"]["selected"])
        self.assertIsNone(measured["selected_run_failures"])
        self.assertIsNone(measured["selected_run_outcomes"])
        self.assertIsNone(measured["full_minus_selector_and_selected_seconds"])

    def test_comparison_still_measures_both_by_default(self):
        self.args.skip_identical = False
        self.assertEqual(self.compare()["selected_run"], "measured")
        self.assertEqual(self.runs, ["pion-shadow-full", "pion-shadow-selected"])

    def test_swapping_one_binary_for_another_is_detected(self):
        self.args.skip_identical = False
        self.selected = FULL.replace("alpha", "beta")
        with self.assertRaisesRegex(ValueError, "identities differ"):
            self.compare()


if __name__ == "__main__":
    unittest.main()
