# Short feedback loops for Rust

`cargo pion verify` turns a Git diff into an ordered list of commands. Start in a
Git checkout with a lockfile, the [source build](usage.md#from-source) and Clippy.
The command previews the plan unless you pass `--execute`. Only execute in
workspaces you trust. Cargo can run build scripts, proc macros and tests.

## A typical edit

Start with a clean checkout. Save an index of the commit you intend to edit.

```sh
cargo pion index --output target/pion/before.scip
```

Change a function. Preview the jobs, then run just the selected tests.
Use `--scip-revision base` only if the index belongs to the exact `--base` commit.

```sh
cargo pion verify --base HEAD --scip target/pion/before.scip --scip-revision base
cargo pion verify --base HEAD --scip target/pion/before.scip --scip-revision base \
  --stage test --execute --fail-fast
```

For a quick type check, use `--stage check`. To run the type check and lint
together, use `--stage check,clippy`. Each run prints the deferred work.
To avoid the cost of building an index, use existing
[compiler records](usage.md#references-from-the-compiler) with `--refs DIR`
and the appropriate `--refs-revision`. Omit both inputs to use Cargo targets and declared inputs alone.

When the change is ready, re-index the working tree, run every selected
stage and compare test outcomes with a fresh full run.

```sh
cargo pion index
cargo pion verify --base HEAD --scip target/pion/index.scip \
  --execute --audit-full --format json > target/pion/verification.json
```

The default selection includes Git-visible untracked files. A preview can
compare two commits with `--base` and `--head`. Execution always uses the
working tree. Use an ignored path for reports to keep them out of the diff.
`verify` requires the default reference level. Use a matching index, working
tree, Cargo configuration, target, features and toolchain for reproducible
results.

## What runs

| Stage | Unit of work | Why |
| --- | --- | --- |
| `check` | One `cargo check --locked --all-targets` across the affected packages | Type errors can reach dependents even when no test path was found. |
| `test` | `cargo test --locked` with package, test executable and exact name filters where known | Narrow jobs run first in order of selected test count. Packages that require all tests share a command. |
| `clippy` | One `cargo clippy --locked --all-targets` across the build scope, with `-D warnings` | The build scope is computed before narrowing tests. |
| `external` | One trusted runner invocation per selected API scenario or verification ID | A missing runner leaves a selected job pending. |
| `--audit-full` | Additional `cargo test --locked --workspace` with the selected feature set | A fresh workspace run detects failures outside the focused selection. |

Pion uses `--lib`, `--bin NAME` or `--test NAME` when a selected test has a
unique known target root or belongs to a package with a single eligible
build target. If a file cannot be mapped unambiguously, Cargo keeps its
normal target set. Compatible library tests with distinct executables and
no explicit feature requirements share a Cargo invocation. The union of
exact names can run additional tests with the same name. The `witnesses`
list requires each test with a known target to appear in its own executable,
even when a retry runs the whole package. A unit test cannot satisfy a
missing integration test with the same name in another binary.
`--fail-fast` keeps the individual library jobs separate. A successful command that omitted
an expected test name triggers a broader package run. If the name is
still absent, Pion reports `inconclusive`. Refresh the reference data.
A scheduled package or workspace test command with no readable outcomes
is also inconclusive. It cannot be reused as a passing test run.
The Cargo feature set is the one selected for this run. Other target
triples, feature combinations, ignored tests and external suites need
their own coverage.

For unknown changed paths, `workspace_fallback` requests workspace-wide
Cargo checks and keeps the result incomplete even if those commands pass.
Inspect `plan.uncovered`. See the [selection rules](usage.md#how-a-change-spreads)
for package, symbol, scenario and deployable scope.

## Choose test targets

Pion uses Cargo metadata to recognize a unique, default-enabled integration
test root such as `tests/receipt.rs`. An edit to a named test can select that
test alone with an index. An edit outside individual tests, such as adding
`mod support;`, selects the entire `receipt` executable. Shared modules,
ambiguous roots, feature-gated targets and references from another source
keep the ordinary selection rules. When the build plan only needs integration
executables in one package, check and Clippy use the same `--test` flags.

For other files, opt in per package in `Cargo.toml`. Paths are relative to the
package. Use an exact file path for each test input and list **all** integration
targets that exercise it.

```toml
[package.metadata.pion]
documentation = ["README.md", "docs"]

[package.metadata.pion.test-inputs]
"src/space/map.ts" = ["checks", "comparison", "narrowing"]
```

Only declared Markdown documents can leave the Rust scope. Pion checks for
direct Rust reads, include macros and build script references. An unknown
target keeps the broader scope. These declarations are assumptions about
the project. Review them when a build script, generated input, dynamic path
or new test changes what reads a file. Leave a file undeclared when its
consumers are uncertain. Keep separate checks such as TypeScript type
checking and browser tests in CI. Checks selected via `--checks` still
see documentation and assets. Without a matching checkout, a historical
`--head` comparison falls back to the ordinary file rules.

With an index of the edited source, Pion can also match a private named
import to its consumers, a private module to its indexed functions, and
an implementation header to the methods on the same type and trait.
The JSON field `scopes` records the path, one-based line and definitions.
Globs, ambiguous scopes, missing references and unresolved deletions
keep the broader fallback. A package-wide reason in the same change
takes precedence over all narrower selections.

## Add observed calls

Capture a trace once on the same clean revision as the reference index.
This runs the workspace tests in temporary copies, so use a trusted checkout.

```sh
cargo pion index --output target/pion/before.scip
cargo pion trace --format json > target/pion/before.trace.json
# After editing
cargo pion verify --base HEAD --scip target/pion/before.scip --scip-revision base \
  --trace target/pion/before.trace.json --stage test --execute
```

`plan`, `run` and `verify` accept `--trace` with `--scip` or `--refs`.
Observed paths can add tests, including tests that launch a Cargo binary
whose entry point then calls the changed function. The static coverage
fallback remains active. Check `trace.matched_probes`, `excluded_probes`
and `stale_files` for gaps. An observed edge needs a matching source
fingerprint and a unique definition at the recorded location.

## Run a few tests first

Keep a previous nextest JUnit file in an ignored directory. Repeat
`--timings` to use multiple reports. With this option alone Pion orders
test jobs using historical duration and failures, retaining all selected
work. For early feedback on a change that requires a full run, add
`--first N` and a matching reference index.

```sh
cargo pion verify --base HEAD --scip target/pion/index.scip \
  --timings target/pion/full.xml --first 5 --execute --format json
# Follow up with all selected stages and an independent full run.
cargo pion verify --base HEAD --scip target/pion/index.scip \
  --timings target/pion/full.xml --execute --audit-full
```

Pion ranks measured jobs by mean summed test time divided by the smoothed
failure rate `(failed reports + 1) / (reports + 2)`, lowest first. The
estimate excludes compilation and startup. It cannot predict wall time
for a parallel suite. Add `--prioritize-similar` to break ties by shared
references. Unmeasured jobs follow in their original order.

`--first` chooses up to N measured names reachable from the change. It
cannot introduce names from a report. A consistent historical binary ID
can help choose a current Cargo target for this partial run. The full
schedule ignores these hints. Compatible consecutive names share a command
unless `--fail-fast` is set. Ambiguous names can match several executables,
and a missing name triggers the normal retry. With no measured candidates
the command returns an error. Use `--stage test` for the selected scope.

The entire normal schedule stays in `deferred`. Even when the quick pass
succeeds, `execution.complete` remains false. Run without `--first` to
finish. The flag cannot be combined with `--stage` or `--audit-full`.

## Order tests by shared references

```sh
cargo pion verify --base HEAD --scip target/pion/index.scip \
  --prioritize-similar --stage test --execute --fail-fast
```

Use `--scip` or `--refs`. Each traced test has a path from a changed
definition to the test definition. For each endpoint, Pion takes its
own symbol ID and the distinct definitions it references directly.
This gives a direct caller one shared dimension even when the changed
function references nothing. The score is the cosine of these two sets,
weighted by inverse frequency among graph vertices. Pion uses the existing
selection graph, without parsing every function body or loading a model.

The largest score in a selected test job determines its position. In
JSON, `jobs[].priority` identifies the package, test, changed symbol and
cosine. Ties retain the usual order by number of expected names and
plan order. Unscored narrow jobs follow scored ones. Broad fallbacks,
stages, Cargo flags, batching, required witnesses and reuse keys keep
their normal behavior. This flag alone never drops a job. With
`--fail-fast` a different failure may be seen first. A requested
`--audit-full` still runs even after a failure. See [function similarity](quality.md#compare-functions)
for the distinct signals used in a design review.

## External checks

```sh
cargo pion verify --base HEAD --checks checks.toml --scenarios api/tests/scenarios \
  --stage external --runner /absolute/path/to/trusted-runner --execute
```

The runner receives exactly two arguments. Pion invokes a program directly
without interpreting a shell command. It inherits the working directory
and environment of the invocation. Run from the repository root when using
repository-relative paths. A minimal allowlist could look like this.

```sh
#!/bin/sh
set -eu
case "$1/$2" in
  check/balance-proof) exec lake build Balance ;;
  scenario/api/tests/scenarios/refund.yaml) exec ./tests/run-refund ;;
  *) echo "Unknown verification job" >&2; exit 1 ;;
esac
```

Use your project's actual jobs. The [manifest](usage.md#select-verification-jobs)
describes inputs and invariants. It contains no commands. The runner owns
the result and must return success only after performing the check. Its
exit code alone does not supply a proof or a review attachment. To show
recorded evidence in Space, supply
[revision-bound results](quality.md#link-a-property-to-its-verification).

## Read the result

`--format json` includes `changes`, `plan` with selection reasons,
`build_packages`, `workspace_fallback`, `jobs`, `deferred` and `execution`.
The latter is null in previews. `execution.jobs[i]` is the result of
`jobs[i]`. Use `status`, `tests`, `failures`, `fallback` and `detail` to
explain each result. A deadline of `--timeout` seconds applies to each
invocation. `--fail-fast` skips later jobs after an unsuccessful one and
still runs the requested audit.

- `passed` covers the requested stages. `complete` also requires no
  deferred jobs. A partial run may exit successfully. A complete run
  covers the scheduled work, which can be empty for a clean checkout.
- `planning_ms`, `elapsed_ms`, `first_failure_ms` and each job's
  `elapsed_ms` separate planning, end-to-end time and time to a failure.
  A failed job is timed when it returns. Measure index creation separately.
- `audit.observed` counts readable libtest outcomes. `audit.missed` lists
  failing tests absent from the focused run. `audit.unverified` lists
  possible misses with incomplete execution or ambiguous names.
  A failed full suite fails verification even if all failures were selected.
  A full run with no readable outcomes is inconclusive.
- Exit 0 means a preview or a successful requested scope. Exit 2 means
  failed, pending or incomplete verification, including a required
  re-audit. Tool and argument errors also return nonzero. Check the report
  before interpreting a nonzero status as a test failure.

## Reuse with a known context

Reuse is opt-in. Limit it to a trusted local directory outside the repository
or ignored by Git. Use deterministic tests and a context ID that changes
with ignored or generated files, credentials or services used by tests,
external configuration, non-workspace dependencies and environment settings
that affect the result. Use opaque IDs and keep secrets out of command lines.
If these inputs are unknown, run without reuse.

```sh
cargo pion index --reuse-dir target/pion/reuse --context local-v1
cargo pion verify --base HEAD --scip target/pion/index.scip \
  --stage test --execute --reuse-dir target/pion/reuse --context local-v1
cargo pion verify --base HEAD --scip target/pion/index.scip \
  --execute --audit-full --reuse-dir target/pion/reuse --context local-v1
```

Pion includes the Git root, HEAD, file contents and Unix modes of all
Git-visible inputs, the working directory, context, tool versions and
selected Rust/Cargo settings in the cache identity. These settings include
`CARGO_TARGET_DIR`, `CARGO_BUILD_TARGET_DIR` and `CARGO_BUILD_BUILD_DIR`.
Pion checks the tree again before publishing results. Symlinks and submodules are unsupported.
Index reuse also verifies a digest of the index and diagnostic log.
Individual Cargo results include the command and expected names. The
cache never substitutes for a full audit, a broader retry, an external
check, or a failed job. A failed audit blocks reuse for that input until
a fresh audit passes. Keep separate caches across trust boundaries.

A different diff can legitimately select more work. Compare wall time
with and without reuse on the same machine, with the same Cargo target
directory. Keep [shadow runs](shadow-ci.md) to detect selection gaps
before relying on the fast path.

## Update an index after small edits

To opt in, start with a Git-backed Rust source tree and use the same trusted
reuse directory and context for both invocations.

```sh
cargo pion index --incremental --reuse-dir target/pion/reuse --context local-v1
# Edit the source or documentation
cargo pion index --incremental --reuse-dir target/pion/reuse --context local-v1
```

Matching inputs restore an exact index. For changed inputs Pion checks the
previous snapshot, its digests and the committed source. It can reuse
declared documentation changes and remap SCIP positions for inserted or
removed blank lines and ordinary line comments when tokens and columns
are preserved. It also accepts equal-width decimal changes in a bare
integer return from a simple, unannotated function. The verification
result cache still requires the exact checkout. Any unsupported edit,
missing mapping, tool change or damaged entry triggers a fresh index.
Diagnostics on a remapped index describe the previous full generation.

## Measure the trade-off

Run the [feedback benchmark](../scripts/pion-feedback.py) after
`cargo build --locked --bin cargo-pion`. It copies the four-package
fixture to a disposable Git repository. One variant adds unrelated test
binaries to measure the cost of compiling and linking them.

```sh
python3 scripts/pion-feedback.py --out target/pion/small.json
python3 scripts/pion-feedback.py --extra-targets 16 --out target/pion/more-binaries.json
```

The script records wall times and raw outcomes for a fresh index, an
index restore, planning, selected execution, a plain workspace run and
the first failure. It uses independent empty Cargo target directories for
the focused and workspace cases, then repeats each with warm builds. The
full comparison is `cargo test --workspace --locked --no-fail-fast`.
The combined stage and audit measurement includes type checks and lint.
Keep these measurements separate. Record the index cost if you do not
already have reference data.

The `>=` edit survives the fixture tests. The `<` edit must produce failures
in both the selected and full runs. The script fails if the fresh audit
finds missed or unverified failures. Repeat measurements on an idle
machine. A tiny warm suite can finish in less time than it takes to plan,
verify cache inputs and start Cargo. Choose the fastest reliable path
for the workspace at hand.
