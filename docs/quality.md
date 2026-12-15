# Reviewing a change

Start with a [source build](usage.md#from-source) and a Git checkout.
The default review needs only a fresh index. Add evidence as you collect
it. All examples use the current working tree, including edits to tracked
files. The commands that copy sources require `--include-untracked` to
include new files before they enter Git.

## Find the code and the tests

```sh
cargo pion index
cargo pion insights --scip target/pion/index.scip --history 100 \
  --label before --format json > target/pion/before.json
cargo pion space --scip target/pion/index.scip --history 100
```

Open `target/pion/space.html` and choose **設計レビュー → 改善候補**.
Choose a function, then **影響とテスト経路**. Follow a path to a test
and inspect its assertions. **唯一のテスト** simulates removing a test
without editing the source. A single test can reach a function through
several routes. It still counts once. The view groups functions by their
sole static test and, separately, their sole observed test. A function can
appear in both groups. Check the alternatives and remaining API scenarios
before removing any tests. The JSON lists are `quality.single_tests` and
`quality.observed_single_tests`.

The review distinguishes Cargo integration test targets and some local
definitions that share a symbol name. Ambiguous definitions stay out of
the graph. **外部入力** shows source locations for embedded files,
`sqlx::query_file!` and related macros, Cargo binaries, environment
keys, file reads and build inputs. Paths such as `include_str!("page.html")`
resolve relative to the source file. A relative runtime read can depend
on the process working directory and can remain unresolved. The review
reads variable names only. These findings do not narrow `plan`.

**改善候補** gives priority to a function with a surviving mutation.
Other suggestions require at least two signals, including at least one
of the first three below. Inspect each reason before refactoring.

| Signal | What counts |
| --- | --- |
| Branch complexity | At least 10. Start at one, then add conditionals, loops, `?`, `&&`, `||`, extra match arms and their guards. This is a syntax estimate. |
| Direct dependents | At least five indexed symbols depend on the function. |
| Reference in a cycle | The function contains an example reference to a file in the same cycle group. |
| File changes | At least three in the optional `--history` sample. The count applies to the file. |
| Static paths | No path to a Rust test or supplied API scenario, or just one reachable Rust test. |

The [view guide](usage.md#review-dependencies-and-tests) covers source
navigation, cycles, comparison of two files and scenario discovery.
JSON keeps the graph at the top level. `quality.functions` uses the same
symbol IDs. Its `test_witnesses` has zero, one, or two distinct IDs.
Two means at least two. Follow `symbols[].dependents` with a visited set
to enumerate every reachable test.

## Compare revisions

Save a report before editing. After editing, rebuild the index. Keep
snapshots outside any directory that will be cleaned during the build.

```sh
cargo pion index
cargo pion insights --scip target/pion/index.scip \
  --snapshot target/pion/before.json --label after \
  --deny-new-cycles --deny-lost-tests
cargo pion space --scip target/pion/index.scip \
  --snapshot target/pion/before.json --label after
```

Pass `--snapshot` repeatedly, oldest first. **時系列** shows each
transition in reverse chronological order. Pick a file to center the graph,
then switch dates to see how its dependencies changed. The diagram
distinguishes added and removed edges. Source links open today's checkout.
For the separate 3D comparison against `HEAD`, use
[`--base-scip`](usage.md#explore-a-workspace-in-3d).

The two flags above compare the current graph with the **last** snapshot
and return 2 after printing the report if a check fails. A new cycle
means a new set of mutually reachable files. An expanded group also
counts. A lost test means a function with a Rust test path now has none.
Pion matches unique pairs of file path and qualified function name across
both reports, allowing line moves. Renames, moves between files and
duplicate keys are outside that comparison. Check `delta.compared` and
index diagnostics. Use the same workspace, settings and indexer for both
reports. `--deny-cycles` checks every current cycle.

## Enforce architecture boundaries

Create `pion-policy.toml`. This example prevents UI code from depending
on storage, even through another file.

```toml
[[rules]]
id = "ui-storage"
from = "src/ui"
deny = "src/storage"
indirect = true
except = ["src/ui/test_support.rs"]
```

```sh
cargo pion insights --scip target/pion/index.scip \
  --policy pion-policy.toml --deny-violations
cargo pion space --scip target/pion/index.scip --policy pion-policy.toml
```

Each rule needs a unique ID. Use workspace-relative files or directory
prefixes, or `.` for the entire workspace. Globs are unsupported. Rules
follow direct references by default. They also see resolved input paths,
including files outside the Rust index. `except` excludes endpoints.
An excepted intermediate file can still form a link. **依存ルール** shows
one shortest path for each prohibited pair, up to 100 examples per rule.
A rule with no matching source or destination cannot establish a
violation. Inspect the match counts. `--deny-violations` returns 2 after
reporting any violations. [Pion's own rules](review/pion-policy.toml) give
a working example.

## Measure what the tests detect

Preview a small set first. Choose a workspace-relative file, directory or
one-based `path:line`. The default limit is ten candidates.

```sh
cargo pion mutate src/lib.rs --limit 3
cargo pion mutate src/lib.rs --limit 3 --execute --timeout 600 \
  --format json > target/pion/mutations.json
cargo pion space --scip target/pion/index.scip \
  --mutations target/pion/mutations.json
```

Only `--execute` runs mutation trials. Each trial changes one operator,
boolean literal, or embedded `include_str!` or `include_bytes!` resource.
For example, a surviving `>=` to `>` edit suggests testing equality.
Check whether the two behaviors can actually differ for valid inputs.

| Result | Meaning |
| --- | --- |
| `listed` | Preview only. |
| `killed` | Tests ran with the same inventory and a test failed. Review the reported failures for flakiness. |
| `survived` | The same tests passed after the edit. |
| `build_error`, `timeout`, `inconclusive` | The trial cannot show that the tests detect the edit. A changed test inventory is inconclusive. |

`--deny-survivors` returns 2 for survivors. Any unresolved trial takes
precedence and returns 3. A failing or empty baseline stops the experiment.

## Compare runtime calls with references

```sh
cargo pion trace --timeout 600 --format json > target/pion/trace.json
cargo pion space --scip target/pion/index.scip \
  --trace target/pion/trace.json --mutations target/pion/mutations.json
```

The second test run adds a temporary local recorder dependency to the
copy. Pion requires the tests to pass with the same inventory. The
recorder counts nesting between instrumented functions on one thread.
It also links supported `std::process::Command::new` launches in tests
to the corresponding Cargo test binary by executable path. **実行トレース**
labels these process transitions separately. It records function IDs,
counts and test associations. It collects no argument or return values.

In **テスト経路**, choose **実測のみ** to find functions with an observed
test and no static Rust test path. Open a test under **実行時に確認したテスト**
to see an example route through its observed calls. Each step is linked
to the evidence for that edge. All steps share the same test. A route
reconstructed from counts cannot establish the order or stack of one
particular execution.

A static reference might never execute, and an observed pair can span
an uninstrumented intermediate call. Thread handoffs, asynchronous,
constant, unsafe or foreign functions, generated code, custom harnesses
and some CLI launches can leave gaps. Instrumentation can affect timing
or fail to compile in some workspaces. Check skipped and unmatched probes.

### How both experiments run

Run experiments on trusted code. They execute the project's build scripts
and tests with the caller's permissions, environment and access to external
services. Private temporary copies protect the checkout from Pion's
edits. They provide no isolation for side effects of the tests themselves.

Pion copies Git-tracked files under the workspace root, skips deleted
files and rejects symlinks and submodules. Ignored files, Git history and
path dependencies outside the copy are unavailable. Use
`--include-untracked` for Git-visible new files. Keep build dependencies
cached for offline use. Each invocation runs
`cargo test --workspace --no-fail-fast --offline` with a private target
directory. Pion adds `--locked` if the copy has a lockfile, except when
the trace run needs the extra path dependency. `--timeout` applies to
each Cargo invocation including compilation, with a default of 300 seconds.

The reports use source fingerprints to avoid attaching old observations
to edited files. A change elsewhere in the workspace can still affect
results. Collect new reports after relevant edits. Any saved Space HTML
contains source code. Treat reports and HTML as private project data.

## Link a property to its verification

Declare the [verification inputs](usage.md#select-verification-jobs)
in `pion-checks.toml`. Paths here are relative to the **Git root**.
An optional `symbol` on an implementation input must name a unique
indexed function under that path. Use the qualified name shown in the
review. The job still covers the full path in a plan.

```sh
cargo pion plan --base HEAD --scip target/pion/index.scip \
  --checks pion-checks.toml --format json > target/pion/plan.json
cargo pion space --scip target/pion/index.scip \
  --plan target/pion/plan.json --checks pion-checks.toml
```

A plan selects jobs. The CI workflow owns the command for each ID. After
the verifier runs, its adapter can write a JSON record like this example.

```json
{
  "revision": "example-revision",
  "checks": { "order-state-model": "inconclusive" }
}
```

Pass `--checks pion-checks.toml --check-results results.json` to
`insights` or `space`. The accepted outcomes are `passed`, `failed`,
`inconclusive` and `skipped`. Undeclared IDs are rejected. Missing
outcomes remain unreported. Verify the displayed revision before relying
on an external result. Pion does not run a prover or validate a proof.

## Try it in the Pion repository

These commands use the [rules](review/pion-policy.toml) and
[job declarations](review/pion-checks.toml) in this repository. They
also include new Rust files in a development checkout.

```sh
cargo build --locked
pion_from_checkout() { ./target/debug/cargo-pion pion "$@"; }
pion_from_checkout index
pion_from_checkout insights --scip target/pion/index.scip --history 100 \
  --policy docs/review/pion-policy.toml --deny-violations \
  --checks docs/review/pion-checks.toml
pion_from_checkout space --include-untracked --scip target/pion/index.scip --history 100 \
  --policy docs/review/pion-policy.toml --checks docs/review/pion-checks.toml
```

Open **仕様と検証** and select `design-review-ui`. The manifest links the
page generator to its Rust and [browser checks](ci.md#check-changes-to-the-dependency-graph).
The focused test also works without an index. The mutation command
below checks that an empty dialog or an empty script causes test failures.

```sh
cargo test --locked --test checks space_offers_the_design_review
dialog_line=$(grep -n 'include_bytes!("space/insights.html")' src/space.rs | cut -d: -f1)
script_line=$(grep -n 'include_bytes!("space/quality.js")' src/space.rs | cut -d: -f1)
pion_from_checkout mutate --include-untracked --execute --timeout 900 \
  --deny-survivors "src/space.rs:$dialog_line" "src/space.rs:$script_line"
```

Run `cargo test --locked capped_witnesses_agree_with_full_reachability`
to check `unique-test-reachability` for all directed graphs and sets
of test roots on three vertices. Run `cargo test --locked --test checks
declared_checks_explain_matches_and_conservative_fallbacks` to exercise
the `verification-selection` examples.
