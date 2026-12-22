# Reviewing a change

Start with a [source build](usage.md#from-source) and a Git checkout.
The default review needs only a fresh index. Add evidence as you collect
it. All examples use the current working tree, including edits to tracked
files. The commands that copy sources require `--include-untracked` to
include new files before they enter Git.

## Review the working tree against Git

For a trusted repository where the edits are already in progress, run

```sh
cargo pion review --base HEAD --history 100 --include-untracked
```

Open `target/pion/review/space.html` and choose **設計レビュー → 時系列**.
This command reconstructs the selected commit in a temporary local clone.
It uses the current Pion binary to index and analyze both versions. It
leaves the working tree and staging area in place. Indexing can run Cargo
build scripts and proc macros at both revisions. The workspace manifest
must exist at the same relative location. Use a fully populated local
repository. Submodule contents and Git LFS objects require separate setup.

By default `review` saves `before.json`, `insights.json`, a selected
`plan.json`, a `verify.json` execution **preview** and the HTML page.
Use `--output DIR` for a different destination. Choose an ignored directory
or a location outside the repository and keep it private. Generated files
are replaced on reruns. `--json-only` skips the source-embedding page.
Inspect the current and base SCIP logs for indexing gaps. For a baseline
other than HEAD, use **時系列** for the historical comparison. The separate
3D highlights on the working tree are relative to HEAD.

For an edit on the same commit, use `--base-scip target/pion/review/base.scip`
to skip rebuilding the baseline index. Use `--scip` only if an index already
exists for the current working tree. Rebuild each index after its inputs
change. The automatic baseline uses the same workspace-relative `--policy`,
`--checks`, `--responsibilities` and `--scenarios` paths at each revision.
An input first added in this change is reported and omitted from the
historical side. `--deny-regressions` retains the reports and exits with 2
when the comparison finds a regression. Tool errors fail the command.

For a saved baseline, a different set of attachments on each side, or
existing compiler records, use the separate commands below.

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

## Read cohesion and coupling

Start with **設計レビュー → 凝集と結合**. Pick a file. Select a function
in one of its clusters, then open **データ共有** to follow its field
accesses. Select **結合の根拠** to compare two files. A shared file, an
observed call and a frequently shared commit are different kinds of
evidence. A direct reference between files does not imply a runtime call.

| Question | How to interpret `quality.design` |
| --- | --- |
| Do the functions work together? | Each `modules` entry represents one source file. Join indexed production functions when they depend on one another inside the file or use the same resolved field. `cohesion_percent` is the percentage of unordered function pairs in the same connected component, rounded down. Fewer than two functions give null. Four functions split 3+1 give 3 of 6 pairs, or 50%. |
| Where does a change spread? | `incoming` and `outgoing` count distinct files in the static graph. `impact` counts files reached through reverse references, excluding the starting file. `truncated` signals a 1,024-file lower bound. `packages` shows declared local path dependencies and reverse reach, which can include optional dependencies. Use `verify` for actual Cargo selection. |
| Is state shared? | `resources` distinguishes resolved fields, files and environment keys. `uses` distinguishes direct reads, writes, updates, mutable borrows and method receivers. A method call may or may not mutate its receiver. `foreign_fields` counts distinct accessed fields defined in another file. Unresolved field occurrences stay in `unresolved`. |
| Is there a dependency without a direct reference? | `connections` combines references in each direction, observed calls, shared resources and optional Git co-changes. To avoid quadratic expansion a resource used in over 32 files stays on its own evidence page. `large_resources` counts those resources. |
| Is a rule repeated? | `profiles` records branch complexity, declared visibility, static test evidence, optional runtime samples and surviving mutations. Matching bodies compare normalized Rust tokens of at least 40 bytes. Different code can implement the same rule. Identical code can serve different purposes. |

**責務と規則** shows proposals based on names, body tokens, data and optional
[agent input](agent.md). Confirm, edit or reject a proposal and export
your decisions. `domain_links` projects actual static references onto
confirmed groups. The `domain_references` metric tracks directional changes
between two groups when both reviewer decisions still resolve and cover the
same selectors. A file can belong to several groups. Inspect the source
before changing boundaries. These measurements are independent of
test selection. The graph does not prove functional correctness,
execution order or complete data flow.

## Compare functions

**設計レビュー → 関数の距離** finds relationships even when neither
function references the other. Pick an axis, inspect the shared callers,
definitions, data, tests or verification jobs, then follow a link to
the source. The CLI accepts a definition's `PATH:LINE`, qualified name
or numeric symbol ID. IDs only have meaning within one index.

```sh
# In Pion itself, after running cargo pion review
cargo pion insights --scip target/pion/review/index.scip \
  --near src/verify/targets.rs:10 --limit 5
cargo pion insights --scip target/pion/review/index.scip \
  --near src/verify/targets.rs:10 --against src/verify/targets.rs:47 --format json
cargo pion insights --scip target/pion/review/index.scip \
  --near src/verify/targets.rs:10 --axis tests
```

**A distance of zero means the same direction on that axis.** The
distance is `1 − cosine`. With evidence on both sides and nothing in
common, two sparse vectors have distance 1. A missing or empty vector
gives `null` (未測定). A direct reference can exist at distance 1. Check
`direct` and the examples in `shared` alongside the numbers.

| `--axis` | What is compared |
| --- | --- |
| `structure` (default) | Distinct referenced definitions and referring production functions. A reference to a type counts. Incoming and outgoing references have separate dimensions. Self-references are excluded. |
| `data` | Resolved field IDs and identified external resources. A shared spelling on unrelated types does not make two fields equal. Follow the data view to distinguish reads from writes. |
| `tests` | Distinct tests that can reach the function through the static reference graph. Functions reached by more than 64 tests have no score on this axis. `test_overflow` reports the number omitted. Runtime observations remain separate. |
| `specification` | Verification jobs with an invariant whose available inputs match the function. Supply `--checks FILE`. This records scope, independent of whether a verifier passed. |
| `history` | Shared Git commits divided by the geometric mean of the two **file** change counts. Use `--history N`. This requires distinct files, at least 3 changes together and excludes edits touching more than 30 Rust files. |
| `meaning` | Cosine between optional embeddings produced by the same model. The range is −1 to 1, giving distances from 0 to 2. |

For the first four axes, each feature occurs at most once in a function.
Its weight is `1 + ln((N + 1) / (df + 1))`, where `N` is the number of
matched production functions and `df` counts functions having that
feature. Each axis is normalized separately to unit Euclidean length.
The inner product is the cosine. There is no combined quality score.

`--near` scans every other matched function, counts all measurable pairs
in `comparable` and ranks positive matches by decreasing cosine, breaking
ties by symbol ID. The meaning axis includes zero and negative values.
`--min-shared 2` restricts the ranking to pairs with two or more shared
features on the selected axis. For history this counts shared commits.
The meaning axis has no discrete feature count. `shared_count` counts
all shared features before limiting examples. This helps distinguish
a short helper with one common caller from a pair sharing several types.
`--against` returns the requested pair even when evidence is missing.
In the full report, `quality.similarity.pairs` is the union of up to five
positive neighbors per function per axis. File history annotates those
pairs without generating candidates. The overview skips features shared
by over 512 functions when gathering candidates, but includes them in
scores. If `embedding_count² × dimensions` exceeds 200 million,
`embeddings.restricted` signals that only candidates from the sparse
features get a meaning score in the overview. Use `--near` for an exact
search. Each pair retains up to three shared examples per feature kind.

`quality.design.modules[].structural_similarity_percent` averages over
**all** pairs of functions in the file with structural evidence, including
orthogonal pairs and those missing from the overview. `vector_functions`
reports coverage. Fewer than two comparable functions give no mean.
A file can be fully connected through one hub while having few shared
references. Compare the mean with cohesion, changes in coverage and
the surrounding corpus. The timeline reports changes only if local
reference features changed as well. This suppresses weight changes
caused solely by edits elsewhere. These entries are for review only.

### Optional local embeddings

Use `insights --format agent` to obtain `revision` and `functions[].id`.
With `--focus src --include-code` you can also get text to embed locally.
Use the actual digest and IDs from that packet in a private JSON file.

```json
{
  "revision": "<digest from the same graph>",
  "model": "local-example-v1",
  "vectors": [
    {"function": 12, "values": [0.7, 0.2, -0.1]},
    {"function": 27, "values": [0.6, 0.1, 0.0]}
  ]
}
```

Pass `--embeddings FILE` to `insights`, `space` or `review` (current side).
Partial coverage is allowed. Duplicate or unknown IDs, stale revisions,
empty, zero, non-finite and unequal-length vectors are rejected. Pion
normalizes the vectors locally. Reports contain model metadata and
scores, without the raw vectors. Pion does not call an embedding service.
Similarity cannot waive tests or fail `--deny-regressions`. The independent
[verification ordering option](verify.md#order-tests-by-shared-references)
only uses existing selection paths.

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
Pion first matches unique file paths and qualified function names, allowing
line moves. For remaining functions it matches unique, unchanged signature
and body tokens after removing the function name and visibility. This
recognizes some moves and renames. Ambiguous duplicates are left unmatched.
Inspect `delta.moved`, `compared`, `unmatched_before`, `unmatched_after`,
missing sources and index diagnostics. An unmatched function may have
changed name and behavior together. Use the same workspace, settings,
policy, verification declarations and indexer on both sides.

`--deny-regressions` includes new cycles and lost test paths. It also
checks the following changes against the last snapshot.

- An increase in branch complexity reaching at least ten, including
  new or unmatched production functions already at that threshold.
- More violations, a removed or changed boundary rule, or loss of all
  matching endpoints on one side of a previously active boundary.
- A removed or changed invariant, a removed verification input, or a
  previously resolved input that no longer resolves.

An explicit `renamed_from` on a `build` input records a one-to-one move as
`verification_input_moved` for review. Both paths must identify tracked,
nonempty regular files in their respective snapshots. The old path must
be gone and the new one newly declared on the same job. A directory, a
missing file or a baseline without file evidence still blocks the comparison.
The declaration documents intent. Run the underlying check to confirm it
still covers the same behavior.

`quality.timeline[].delta.changes` includes the direction, metric, affected
subject, previous and current values and a suggested investigation.
Changes such as increased fan-in, a cohesion drop or a repeated body
request review. A shared abstraction can legitimately gain callers.
Keep the original snapshot when investigating a change to a rule.
Old graph-only reports remain readable. `delta.profiles_compared` counts
matched production functions with source evidence on both sides. If the
baseline lacks design data or this count is zero, `delta.comparable` is
false. The comparison is inconclusive and `--deny-regressions` exits 2.
This can happen even after a legitimate rewrite. Inspect the unmatched
functions before accepting a new baseline. `--deny-cycles` and `--deny-violations` check
the entire current graph, including existing findings.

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
below checks that an empty dialog or any missing review script causes test failures.

```sh
cargo test --locked --test checks space_offers_the_design_review
dialog_line=$(grep -n 'include_bytes!("space/insights.html")' src/space.rs | cut -d: -f1)
map_line=$(grep -n 'include_bytes!.*"/map.js"' src/space.rs | cut -d: -f1)
workbench_line=$(grep -n 'include_bytes!.*"/workbench.js"' src/space.rs | cut -d: -f1)
review_line=$(grep -n 'include_bytes!.*"/insights.js"' src/space.rs | cut -d: -f1)
script_line=$(grep -n 'include_bytes!.*"/quality.js"' src/space.rs | cut -d: -f1)
design_line=$(grep -n 'include_bytes!.*"/design.js"' src/space.rs | cut -d: -f1)
similarity_line=$(grep -n 'include_bytes!.*"/similarity.js"' src/space.rs | cut -d: -f1)
pion_from_checkout mutate --include-untracked --execute --timeout 900 \
  --deny-survivors "src/space.rs:$dialog_line" "src/space.rs:$map_line" \
  "src/space.rs:$workbench_line" \
  "src/space.rs:$review_line" "src/space.rs:$script_line" \
  "src/space.rs:$design_line" "src/space.rs:$similarity_line"
```

Run `cargo test --locked capped_witnesses_agree_with_full_reachability`
to check `unique-test-reachability` for all directed graphs and sets
of test roots on three vertices. Run `cargo test --locked --test checks
declared_checks_explain_matches_and_conservative_fallbacks` to exercise
the `verification-selection` examples.

The other declarations name checks exercised by these integration suites.

| Check | Local command |
| --- | --- |
| `design-regressions` | `cargo test --locked --test design --test comparison --test similarity` |
| `focused-verification` | `cargo test --locked --test verify` |
| `improvement-evidence` | `cargo test --locked --test improve` |

The manifest describes the inputs. Commands above run the tests directly.
Using `verify --checks` to execute these jobs also requires a trusted
[runner](verify.md#external-checks).
