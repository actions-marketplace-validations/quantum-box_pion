#!/usr/bin/env python3
"""Turn the latest two insights snapshots into a bounded CI summary."""
import argparse
from collections import Counter
import html
import json
from pathlib import Path


def code(value):
    # Names, paths and rule IDs can contain arbitrary repository text.
    text = " ".join(str(value).split())
    return "<code>" + html.escape(text[:300]).replace("|", "&#124;") + "</code>"


def summary(report):
    quality = report["quality"]
    delta = quality["timeline"][-1]["delta"]
    if not delta:
        raise ValueError("A design baseline is required")
    print("### Pion design review\n")
    if not delta["comparable"]:
        print("**Inconclusive.** No matching function with source at both revisions. "
              "Check the indexes, changed definitions and baseline.\n")
    else:
        print(f"Compared {delta['profiles_compared']} source-backed function pairs.\n")
    print(f"Compared {delta['compared']} functions. Unmatched functions "
          f"include {delta['unmatched_before']} before and {delta['unmatched_after']} after.")
    print(f"Found {len(delta['added_cycles'])} new cycle groups and "
          f"{len(delta['lost_tests'])} lost static test paths.\n")
    for cycle in delta["added_cycles"][:10]:
        print("- New cycle group with " + ", ".join(code(path) for path in cycle[:10]))
    for function in delta["lost_tests"][:10]:
        print(f"- Last test path lost for {code(function['name'])} in {code(function['path'])}")
    changes = delta["changes"]
    counts = Counter(change["direction"] for change in changes)
    print(f"\nMetric changes include {counts['regression']} regressions, "
          f"{counts['review']} for review and {counts['improvement']} improvements.")
    if changes:
        print("\n| Finding | Subject | Measure | Before | After |")
        print("| --- | --- | --- | ---: | ---: |")
        for kind, limit in (("regression", 20), ("review", 8), ("improvement", 4)):
            group = [change for change in changes if change["direction"] == kind]
            for item in group[:limit]:
                print(f"| {kind} | {code(item['subject'])} | {code(item['metric'])} "
                      f"| {int(item['before'])} | {int(item['after'])} |")
    design = quality["design"]
    print(f"\nCoverage notes include {len(quality['missing_sources'])} missing sources, "
          f"{design['totals']['unmatched']} unmatched production functions and "
          f"{len(design['unresolved'])} unresolved field accesses. "
          "See the index diagnostics in the job log.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path)
    args = parser.parse_args()
    summary(json.loads(args.report.read_text(encoding="utf-8")))
