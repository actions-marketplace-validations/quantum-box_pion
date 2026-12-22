# Compare Pion with full CI

The `shadow-selection` job measures Pion on this repository's pull requests.
The existing `check` job still runs the full suite with `cargo test`. The shadow
job runs nextest for the workspace and checks the plan against the full JUnit
report, including when tests fail. A second run normally measures the selected
scope. The script compares the package, executable, name and multiplicity of
the observed cases with those expected from the plan.

CI passes `--skip-identical`. It omits the second run only after a successful
full run when all observed cases match, every workspace package has selection
`all`, the nextest filter matches that exact package set and no input is
uncovered. In this case `measurements.json` records
`selected_run: "identical_scope"`. The second duration, outcomes, failures
and savings are null. There is no `selected.xml`. Leave the flag off for
independent measurements even when the scopes match.

The job summary reports tests observed, failures missed, and elapsed seconds.
Each nextest run uses a separate, empty target directory. The elapsed time
includes compilation and testing. The comparison subtracts the time to build
the SCIP index and compute the plan as well as the selected run time. It measures
one test job on one runner. Other jobs, runner queue time, CLI installation, and
doctests are outside the comparison.
In this repository's CI, `--fixture-manifest` also builds the Rust integration
test fixture's index once for both runs. Its time is recorded separately as
`fixture_index`.

Download the `pion-shadow` artifact to inspect `plan.json`, `measurements.json`,
the audit, and the JUnit reports. `audit.json` contains the number of tests
observed, the number selected out of those tests, the number that failed, and
the identities of the missed failures. Read the missed count together with the
failed count. A run with zero observed failures gives no evidence about failure
detection.

## Replay a merged pull request locally

Build the current CLI, then run the script from a clean checkout of the exact
revision you want to measure. Use the same base revision the PR used. The
example replays the merge of Pion PR #8.

```sh
repo="$(pwd)"
cargo build --locked --bin cargo-pion
git worktree add --detach /tmp/pion-replay e10d2f9
cd /tmp/pion-replay
python3 "$repo/scripts/pion-shadow.py" --base e10d2f9^1 \
  --pion "$repo/target/debug/cargo-pion" --out /tmp/pion-pr8-report
```

The script needs Python 3, cargo-nextest, and the rust-analyzer component of the
tested revision's toolchain. It exits with status 1 for missed failures and
status 2 when it cannot complete a comparison. The output directory must be new.

To consume the audit counts in another workflow, pass `--format json` to
`cargo pion audit`. Supply complete JUnit reports to measure test counts.
