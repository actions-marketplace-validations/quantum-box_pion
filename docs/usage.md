# Using pion

[Project overview](../README.md) · [GitHub Actions](ci.md) · [Design notes](design.md)

[Install](#install) · [Plan and run tests](#plan-and-run-tests) ·
[Output formats](#output-formats) · [Audit a full run](#checking-the-selection)

## Install

### Release binaries

Each release has prebuilt binaries for Linux (x86_64 and aarch64) and macOS
(Apple silicon), with a `SHA256SUMS` file. The install script verifies every
download against it:

```bash
curl -fsSL https://raw.githubusercontent.com/quantum-box/pion/v0.2.0/scripts/install.sh \
  | PION_VERSION=v0.2.0 sh
```

| Variable | Meaning |
| --- | --- |
| `PION_VERSION` | Release to install, such as `v0.2.0`. Default: `latest` |
| `PION_INSTALL_DIR` | Where the binaries go. Default: `$CARGO_HOME/bin` or `~/.cargo/bin` when `CARGO_HOME` is unset |
| `PION_RUSTC_NIGHTLY` | Also install `pion-rustc` built for this nightly, such as `nightly-2026-06-04` |

On Linux, `cargo-pion` is statically linked. `pion-rustc` loads the compiler's
own library, so it must match the nightly that builds your workspace. See
[the release toolchains](../driver/toolchains.txt) and
[how to build the wrapper](#references-from-the-compiler).

### In GitHub Actions

```yaml
- uses: quantum-box/pion@ecffa7483268ccc100df08377bf3a911d0acc197 # v0.2.0
  id: pion
  with:
    version: v0.2.0
    rustc-nightly: nightly-2026-06-04   # omit to install cargo-pion only

- run: rustup toolchain install nightly-2026-06-04 --profile minimal

# Record references during the workspace check
- run: cargo +nightly-2026-06-04 check --workspace --all-targets
  env:
    RUSTC_WORKSPACE_WRAPPER: ${{ steps.pion.outputs.pion-rustc }}
    PION_REFS_DIR: ${{ runner.temp }}/pion-refs

- run: cargo pion plan --base "$BASE_SHA" --refs "$RUNNER_TEMP/pion-refs" --format github-matrix
```

The action is listed as Setup pion on GitHub Marketplace. A release tag
installs that release by default. [Setup pion on GitHub Marketplace](https://github.com/marketplace/actions/setup-pion).

```yaml
- uses: quantum-box/pion@v0.2.0
```

For a workflow that guards a deployment, pin the action to a commit and
`version` to a tag instead, as above, so that nothing can change what the
workflow runs without a change in the workflow.

Run pion once, in a job at the start, and let every other job read its
outputs. [The CI guide](ci.md) shows that layout.

Set `RUSTC_WORKSPACE_WRAPPER` only on the commands that build with the
nightly the wrapper was made for. It loads that compiler's library and cannot
start under another toolchain, which makes every cargo command fail,
`cargo metadata` included.

### From source

Building the CLI requires Rust 1.98 or later and Node.js 22.13 or later
on the build machine (CI uses Node.js 24). Cargo uses Node's built-in
TypeScript support to embed the offline map. It does not run npm or
download any browser packages. The installed CLI and the standalone
page work without Node.js.

To try the version in your current checkout, use `cargo install --locked --path .` or run
`cargo build --locked --bin cargo-pion` and substitute
`target/debug/cargo-pion pion` for `cargo pion` from the checkout root.
To install the version on the public default branch, run

```bash
cargo install --locked --git https://github.com/quantum-box/pion cargo-pion
```

Later, `cargo pion self-update` runs that same build and puts the new
binary in the `bin` directory of the running one. `--tag v0.2.0` installs
a release instead of the latest commit, and `--force` rebuilds a build
that is already installed. It builds from source, so it needs the same
toolchain as above.

Building an index with `cargo pion index` needs `rust-analyzer` on the `PATH`
(`rustup component add rust-analyzer`), and `cargo pion run` needs
[cargo-nextest](https://nexte.st).

## Plan and run tests

```bash
# Crate level: changes in the working tree since a revision
cargo pion plan --base origin/main

# Changes between two revisions
cargo pion plan --base v1.2.0 --head v1.3.0

# Inside crates: build the index of the working tree, then plan with it
cargo pion index
cargo pion plan --base origin/main --scip target/pion/index.scip

# Include API scenarios
cargo pion plan --base origin/main --scip target/pion/index.scip \
  --scenarios api/tests/scenarios

# Run the selected tests with nextest
cargo pion run --base origin/main --scip target/pion/index.scip -- --no-fail-fast
```

To preview a staged plan and run just the selected tests with Cargo, use
[`verify`](verify.md). It supports the same reference inputs, checks and
scenarios as `plan`. The selected and deferred jobs are both visible.

```bash
cargo pion verify --base HEAD --scip target/pion/index.scip
cargo pion verify --base HEAD --scip target/pion/index.scip --stage test --execute
```

## Reuse an index in CI

Building the index is the slow part: rust-analyzer analyses the whole
workspace, and there is no incremental mode. On a workspace of 172 crates it
took 26 minutes and 19 GB of memory, and the index was 344 MB. Planning with
that index takes a few seconds.

So build the index once per commit of the main branch, in CI, and plan every
change against the index of its base:

```bash
# In CI, for each commit on main: build and store the index
cargo pion index --output index.scip

# For a change: fetch the index of the merge base, then
cargo pion plan --base "$MERGE_BASE" --scip index.scip --scip-revision base
```

With `--scip-revision base` a changed line is attributed to the definition
that held it before the change. Code that is new in the change is reached
through the existing lines that had to change to call it; a new item added
between existing items falls back to the whole crate.

The default, `--scip-revision head`, expects an index of the working tree.

## References from the compiler

The index can be skipped altogether. `driver/` holds `pion-rustc`, a rustc
wrapper that records which definition refers to which while the workspace
compiles:

```bash
# Once: build the wrapper with the nightly the workspace builds with
rustup component add rustc-dev llvm-tools --toolchain "$NIGHTLY"
cargo +"$NIGHTLY" build --release --manifest-path driver/Cargo.toml

# Whenever the workspace is checked anyway
RUSTC_WORKSPACE_WRAPPER=/path/to/pion-rustc PION_REFS_DIR="$PWD/target/pion/refs" \
  cargo +"$NIGHTLY" check --workspace --all-targets

cargo pion plan --base origin/main --refs target/pion/refs
```

Starting in v0.2.0, `pion-rustc` writes one JSON file per Cargo compilation
unit. The filename includes Cargo's metadata hash so a test and a benchmark
with the same name can coexist. A `#[bench]` function does not count as a
runnable test. Older record filenames remain readable.

If multiple Cargo packages use the same crate name, Pion qualifies the local
symbols in their paths with the owning package, for example
`fx-auth@test::compares_sizes`. This keeps two `tests/test.rs` targets with
identically named functions separate. References from other crates can still
use an unqualified name, so an ambiguous external reference can widen a plan.

On first use, after upgrading the wrapper, or when changing features, targets
or toolchains, start with an empty `PION_REFS_DIR` and a fresh Cargo
`--target-dir`. Keep these directories together for subsequent incremental
builds. Cargo skips units already in its build cache, and Pion reads every
record in the reference directory. Mixing configurations or reusing a build
cache without its records can give incomplete or stale results.

On the 172-crate workspace a full check took 130 s without the wrapper and
120 s with it. The recording itself added up to 15 s across all crates.
The index took 26 minutes and 19 GB.

The compiler also knows what an index cannot show:

- Code a macro generated. A derived impl is a definition like any other, so a
  call that goes through it is followed, and a change to the `#[derive(...)]`
  line belongs to it. A generated item also depends on the macro definitions
  in its expansion chain.
- Overloaded binary operators, including comparisons inside `assert_eq!` and
  `assert_ne!`. An integration target named `test` keeps its references even
  though the compiler supplies a crate with the same name.
- The impl a trait call runs, whenever the type is known. Only calls through a
  generic parameter or `dyn Trait` fall back to the trait method.
- The impl a standard-library function runs through its bounds. The body of
  `str::parse` is not recorded, but its `F: FromStr` bound, with the type the
  call picks, names `<Limit as FromStr>::from_str`.

The wrapper uses the compiler's internal API and requires a matching
nightly. The records took 851 MB of JSON in that workspace. If the recording
process crashes, the wrapper retries with plain rustc. If the crate compiles
but recording fails, the wrapper tries to leave a `.failed` file. Pion runs
all tests of the marked package when a change touches it or its dependencies.
Only a successful recording of the same unit clears that marker. If the
directory itself is unwritable, discard the incomplete records and rebuild.

## What would run if this line changed

```bash
cargo pion impact --scip target/pion/index.scip crates/auth/src/token.rs:42
```

The command prints one JSON object per `path:line` with the number of crates, tests and
scenarios a change there selects, next to what the crate-level plan would
run. Use it to see how far a change to a given function spreads.

## Output formats

`--format` chooses what `plan` prints:

| Format | Output |
| --- | --- |
| `text` (default) | Crates, tests and scenarios, with the reason for each |
| `json` | The whole plan |
| `nextest` | A filterset for `cargo nextest run -E` |
| `packages` | The selected crates, one per line |
| `github-matrix` | `{"include":[{"package":…,"filterset":…,"features":[…]}]}` for a GitHub Actions matrix, one job per crate |
| `scenarios` | The selected scenario files, one per line |
| `github-output` | `key=value` lines for `$GITHUB_OUTPUT`: everything later jobs need, from one run |
| `github-summary` | Markdown for `$GITHUB_STEP_SUMMARY`: selection counts, reasons, example reference paths, and uncovered files |
| `cargo-test` | Arguments for `cargo test`, one invocation per line, for workspaces without nextest |

Some crates are selected with features: a `Cargo.lock` change that reaches
them only through an optional dependency (see
[How a change spreads](#how-a-change-spreads)). `text` names the features on
the crate and the reason, `json` keeps them in each crate's `features`,
`github-matrix` gives each entry its `features` as `<crate>/<feature>`,
`github-output` adds a `features` array, and `cargo-test` and `cargo pion run`
add `--features`. A filterset cannot say how to build, so `nextest` prints
the features to standard error for you to pass on.

With `cargo-test`, the first line names the crates that run every test, and
the second the crates that run some, followed by `-- --exact` and the test
names; either ends its crate list with `--features` when a crate needs some.
Put your own cargo arguments before each line:

```bash
cargo pion plan --base "$BASE" --refs "$REFS" --format cargo-test |
  while read -r selection; do
    # Unquoted on purpose: one line holds several arguments.
    cargo test --locked --no-fail-fast $selection
  done
```

## Testing one deployable

`--for-package api` keeps only the tests of the crates `api` is built from:
itself and its normal and build dependencies, and the scenarios that belong
to one of them. Use it before deploying one binary of a workspace that has
several: a test of a crate the binary does not contain says nothing about
that deployment.

What `api` is built from is judged as it ships: with its default features,
and the features those turn on in its dependencies. An optional dependency
nothing turns on is not part of the binary. So a `Cargo.lock` change to a
package `api` does not ship selects nothing, and a crate is selected with a
feature only when `api`'s build turns that feature on. A crate that is
selected for another reason, such as a changed file, is selected as before.
With several `--for-package`, the binaries' features are taken together.
Without `--for-package`, a lock change selects every crate that some
feature of its own can build the package with (see
[How a change spreads](#how-a-change-spreads)).

```bash
cargo pion plan --base "$LAST_DEPLOYED" --for-package api --format cargo-test
```

## Check whether a change reaches a deployable

`cargo pion reach` answers a different question from `plan`: does the change
alter the binary built from this crate? It follows the crate's normal and
build dependencies only, built with its default features, and leaves out the
parts of a crate that are never shipped.

```bash
cargo pion reach --base "$LAST_DEPLOYED" --package api --package worker --format json
```

```json
{
  "packages": {
    "api": { "reached": true, "reasons": [{ "reason": "file_changed", "path": "core/src/token.rs", "package": "core" }] },
    "worker": { "reached": false, "reasons": [] }
  },
  "outside": ["deploy/api.Dockerfile"]
}
```

| Changed file | Reaches the crate when |
| --- | --- |
| A file of a workspace crate | The binary is built from that crate, and the file is not under the crate's `tests/`, `benches/` or `examples/` |
| `Cargo.lock` | The set of external packages the crate resolves with differs between the two revisions, in a package the binary is built with. A package behind an optional dependency the default features leave off does not count; one that is gone from the working tree's dependency graph does |
| The root `Cargo.toml` | An entry of `[workspace.dependencies]` that differs names a package the binary is built from. A change to anything but that table and the member lists reaches every crate |
| `rust-toolchain.toml`, `clippy.toml`, `.cargo/` | Always |
| A file no workspace crate owns | Never. It is listed under `outside`, for the caller to match against its own rules (a Dockerfile, a workflow) |

The decision is made per crate, not per definition: a change to any shipped
file of a crate reaches every binary built from that crate.

## Several formats from one plan

Planning reads the whole reference graph. To get more than one format, plan
once, save the plan, and render the others from it:

```bash
cargo pion plan --base "$BASE" --refs "$REFS" --format json > plan.json
cargo pion render --plan plan.json --format cargo-test
cargo pion render --plan plan.json --format scenarios
cargo pion render --plan plan.json --format github-summary >> "$GITHUB_STEP_SUMMARY"
```

`github-summary` shows how many crates run in full and how many individual
tests and API scenarios the plan selects. With a reference graph, the saved
plan also carries one reference path from the changed definition to each test
that Pion could trace. A path can include a type dependency, a trait or a route
registration. The job summary shows a sample of the details. Save
`plan.json` alongside it to inspect the full selection.

`--deny-uncovered` exits with status 2 when a changed file is covered by no
rule, for callers that gate a deployment on the plan.

## Select verification jobs

Pass `--checks` with a TOML manifest to plan formal verification, model
checking, or other jobs that have declared inputs. Each path is relative to
the Git repository root. Files and directories are supported, with a
directory covering its descendants.

```toml
[[checks]]
id = "order-state-model"
invariant = "A shipped order cannot be cancelled."
inputs = [
  { kind = "implementation", path = "crates/orders/src/transition.rs", symbol = "orders::transition::cancel()" },
  { kind = "specification", path = "docs/specs/order-state.md" },
  { kind = "model", path = "formal/order-state/" },
  { kind = "build", path = "ci/check-order-state.sh" },
]
```

```sh
cargo pion plan --base "$BASE_SHA" --checks pion-checks.toml --format json > plan.json
cargo pion render --plan plan.json --format github-output
cargo pion render --plan plan.json --format github-summary
cargo pion space --plan plan.json
```

The saved plan records each job's selection, declared inputs, and the paths
that explain the decision. The `checks` GitHub Actions output lists the
selected IDs. Pion Space shows the same decisions and links declared Rust
files to their source when the workspace map includes them.

A changed declared path selects its job. Missing or untracked inputs and
jobs with no declared inputs are selected with a reason. Changes to the
manifest, workspace-wide build inputs, and paths left uncovered by either
the test plan or the manifest select every registered check. Declare files
that affect the verifier, including its invocation and build configuration.

When renaming a build file, declare its previous path on the new input
for one comparison. For example, use
`{ kind = "build", path = "ci/check.ts", renamed_from = "ci/check.old" }`.
Selection uses the current path. [Design review](quality.md#compare-revisions)
records a verified move for inspection. You can drop `renamed_from` once
the baseline includes the new path.

When planning for an explicit `--head`, check out that revision for Cargo
metadata. Pion reads in-repository manifests and checks declared path
availability in that commit. A manifest passed from outside the repository
is read from disk.

The optional `invariant` describes the property being checked. A `symbol`
on an implementation input links it to a unique indexed function in the
review. Selection still covers the entire path. See
[verification evidence](quality.md#link-a-property-to-its-verification).

## Explore a workspace in 3D

Run this from a Git checkout of a Rust workspace.

```bash
cargo pion space
```

Open `target/pion/space.html` in a browser. The standalone page shows Cargo
dependencies, transitive impact and shortest paths. Drill into a crate to
browse its Rust files and view declarations and references in 3D.
The page is laid out as an editor window. The explorer on the left shows
each crate's files as a directory tree, the panel below lists the quality
findings, and the editor tabs hold the map, the design review and the
files you open.
A click opens a file in a preview tab that the next file replaces; a
double click keeps it. Ctrl+B hides the explorer and Ctrl+J the panel.

Some viewers refuse to open a large page from disk. Add `--serve` to
serve the page at `http://127.0.0.1:8765` after writing it, or give
another local address, such as `--serve 127.0.0.1:9000`. When the port
is taken, the next free one among the 20 above it is used, and the
address it prints is the one to open. Stop it with Ctrl-C. Only the page
itself is served.

Space opens on **構造**. In **差分レビュー**, each galaxy represents a crate
with changed files or a direct dependency on a changed file. Bright stars
mark edits. Hover over a galaxy to see outgoing references in green and
incoming references in blue. With no SCIP index, the arrows show direct
Cargo dependencies between visible crates. Click a galaxy to see files
grouped by directory. Among directories of the same size, stars cluster
more tightly where a larger share of indexed references stay inside the
directory. Hover over a star to see this ratio when available, then
select it to read the source. Press Escape or use **全体に戻る** to
return. With no changes, **銀河（全体）** shows the workspace.
Open **グラフ設定** at the bottom of the explorer to filter by changed
crate or file, or choose **構造と参照** for the directory and reference grid.

Drag to pan. Swipe with two fingers, right-drag or Shift-drag to orbit.
Each galaxy has its own tilt. Turn it edge-on to see the central bulge
and the arms pass in front of it. Nearby stars move farther across the
screen as you pan. Pinch or Ctrl-scroll to zoom and double-click to
re-centre. **視点をリセット** restores the opening angle. Press **/** to search
for a crate and **Ctrl+B** to toggle the explorer. With a SCIP index,
**Ctrl+J** opens the problems panel. Use Command on macOS.

Pass a saved plan from the same workspace to open the test plan panel:

```bash
cargo pion space --plan plan.json
```

Choose a crate to review selection and fallback reasons. Expand a test to see
its reference path, or select the crate in the 3D map. The panel also lists
selected API scenarios and uncovered files.

To resolve references across crates, use an index from the same working tree:

```bash
cargo pion index
cargo pion space --scip target/pion/index.scip --output target/pion/space.html
```

To compare added and removed file dependencies, also pass
`--base-scip path/to/head.scip`. Generate that index from a clean checkout
of the current `HEAD` with the same rust-analyzer version and configuration,
then choose the change review view in the map.

Without an index, declaration references are same-name candidates within the
crate. The HTML embeds the contents of Git-tracked Rust files from the working
tree. Add `--include-untracked` to include new Rust files allowed by Git's
ignore rules. The page loads offline and contains source code, so share it
only with people who can access that code.

## Review dependencies and tests

To compare the working tree with a trusted commit in one step, run
[`cargo pion review --base HEAD`](quality.md#review-the-working-tree-against-git).
Pion gives the temporary checkout its own Cargo target and build directories.
This keeps generated files from that revision out of the working tree's
build, even when `CARGO_TARGET_DIR` is shared. The working tree retains
its normal build settings.

See [design measurements](quality.md#read-cohesion-and-coupling) for
function groups, shared state, responsibilities and data flow evidence.
The [agent guide](agent.md) explains `--format agent`, `--suggestions`,
`--responsibilities` and `improve`.

Use a [source build](#from-source) and a fresh index of the same workspace.
`insights` examines indexed code even when the working tree is clean. It
doesn't run tests or change the plan.

```bash
cargo pion index
cargo pion insights --scip target/pion/index.scip
cargo pion space --scip target/pion/index.scip --history 100
```

Open **設計レビュー** in `target/pion/space.html`. Search by path or function,
or narrow the list to changed files. In the source panel, select an
underlined declaration line number to review its impact. Follow a source
link and choose **設計レビューに戻る** to resume the review.

| View | How to use it |
| --- | --- |
| 参照の集中 | Start with a file that many other files reference. Follow incoming or outgoing links, compare it with a second file, open the 3D neighborhood, or inspect its functions. The index filter lists files with unknown references. |
| 循環参照 | Each group contains mutually reachable files. Follow one loop from each use to its definition. Try removing all references in one direction between two files. If another loop remains, the page shows it. Undo any step without editing the source. |
| 外部入力 | Inspect embedded resources, SQL files, environment keys, file reads and references to Cargo binaries. Check the source of unresolved paths. |
| 同時変更 | Look for files that change together. Inspect indirect references and common dependencies, then use `git show` on the example commits to check for a shared requirement or repeated edits. |
| 時系列 | Pass saved reports with `--snapshot`. Compare adjacent graphs and move the center of the diagram by choosing a file. |
| 依存ルール | Use `--policy` to find prohibited direct or indirect dependencies and follow the path to source. |
| 改善候補 | Review the reasons for each suggestion, including branches, incoming references, changes and surviving mutations. |
| テスト経路 | Explore affected functions and paths to Rust tests and supplied API scenarios. Inspect runtime evidence for the same function. |
| 唯一のテスト | Simulate dropping a test. Inspect functions with one static Rust test path, one observed test, or both. Check for other evidence before deleting a test. |
| 変異テスト | Load `--mutations` to see each edit and which tests detected it. Investigate edits that passed. |
| 実行トレース | Load `--trace` to compare observed calls and CLI launches with static references. |
| 仕様と検証 | Use `--checks` to review properties, inputs and linked functions. Add `--check-results` for external outcomes. |

The [quality review walkthrough](quality.md) includes commands for the
optional inputs. Without them, the corresponding view explains how to
collect the evidence.

Under **2ファイル間の経路を調べる**, select a second file to see the shortest
reference path in each direction and the files both reference directly.
Expand an indirect path to see the evidence for each step. A file can use
one item and define another, so the steps may involve unrelated functions.
The same comparison opens automatically for a pair in **同時変更**.

File edges point from a referencing file to the file defining the item.
Open **参照例** on an incoming or outgoing link to see the first use, its
source line, and the definition. Multiple uses count once per direction.
Each entry in `files[].dependencies` retains the same example in JSON.
The review uses references inside
indexed definitions, excluding same-file edges, external definitions, and
ambiguous targets. The broader Space neighborhood can include imports too.
Paths to tests run the other way, from an item toward its dependents, and
can include inferred trait dispatch. Rebuild the index after edits. An
absent path can reflect missing data or dynamic behavior. A path alone
doesn't establish execution or assertion coverage.

Add `--scenarios path/to/scenarios` to either command, repeating it for
multiple directories inside the workspace. Overlapping directories count
each scenario once. Only resolved handlers lead to scenario paths. Expand
the warnings under the review title to see unresolved requests and source
locations for ambiguous symbols. The CLI also accepts
[compiler records](#references-from-the-compiler).

```bash
cargo pion insights --refs target/pion/refs --scenarios api/tests/scenarios --format json
cargo pion insights --scip target/pion/index.scip --deny-cycles
```

`--deny-cycles` returns exit code 2 after printing a report with one or more
cycles. By default findings return 0. Check the indexed files and any
warnings about missing compiler records before relying on this in CI.
`--limit` controls rows per text section (default 10). JSON includes all
rows, including `ambiguous_symbols` and `scenario_diagnostics`. Policy
examples are capped at 100 per rule. The counts include every violation.
Indexed paths are
workspace-relative and lines start at 1. Each entry in
`functions` indexes `symbols` from 0. Follow `next_test` or `next_scenario`
until a `test` or `scenario` is present. Generated intermediate symbols may
have no source location.

`--history N` reads up to N recent non-merge commits touching Rust files in
this workspace (1–5000). Commits touching more than 30 Rust files are
excluded from all counts. The report pairs current indexed paths that
changed together at least three times. If two files changed together in
three of the four commits touching either, the score is 75%. Shallow
checkouts limit the sample and renames start a new path history. This
signal never adds an edge or selects a test.

## How a change spreads

### Between crates

| Changed file | Tests selected |
| --- | --- |
| An independent `tests/NAME.rs` root or an explicitly mapped test input | The [corresponding integration executables](verify.md#choose-test-targets), or individual tests for an indexed test edit |
| Declared Markdown with no detected Rust consumer | No Rust tests. External checks still see the change. |
| Another file inside a crate (`.rs`, `Cargo.toml`, `build.rs`, SQL, fixtures, ...) | That crate, and every workspace crate that depends on it |
| `Cargo.lock` | The crates that depend on a package the lockfile now resolves differently. When the way to the package goes through an optional dependency the crate's default features leave off, the crate is selected with the features of its own that turn it on, and a crate none of whose features do is not selected |
| The root `Cargo.toml` | The crates built from a package whose `[workspace.dependencies]` entry differs. A change to the member lists alone selects nothing; a change to anything else (a profile, a patch, the resolver) selects every crate |
| `rust-toolchain.toml`, `clippy.toml`, `.cargo/` | Every crate |
| A file no workspace crate owns | None. The file is listed as not covered |

A crate depends on another when its tests are built from it: through normal
and build dependencies transitively, and through its own dev-dependencies. A
dev-dependency does not pass on to the crate's dependents.

`Cargo.lock` lists optional dependencies whatever features are on, so pion
follows features to tell whether `cargo test -p <crate>` builds a package.
If it does with the default features, nothing more is needed. If not, pion
looks for one feature of the crate that turns the package on, taking the one
that turns on the fewest features in all, and failing that, all its features
together. A feature forwarded to another workspace crate
(`evaluation = ["core/evaluation"]`) counts as the crate's own. The plan
records these features, and the outputs that can say them pass them on as
`--features <crate>/<feature>`.

### Inside a crate (`--scip`)

Each changed line of a `.rs` file is attributed to the definition that
contains it. From there pion follows references backwards: whatever mentions
a changed definition is affected, and so on, until it reaches test functions.

| Situation | Rule |
| --- | --- |
| A call through `dyn Trait` or a generic | A change to an impl affects everything that refers to the trait method |
| A struct field or enum variant changes | Everything that refers to the type is affected |
| An item macro generates methods inside an `impl` | Pion follows references to the receiver type when SCIP resolves it to a workspace definition |
| A local `macro_rules!` invocation writes a trait implementation | When all arms name the same literal receiver, the macro and indexed callbacks in its arguments can affect users of that type |
| A `Debug::fmt` or `Display::fmt` implementation changes | If SCIP identifies the core formatting trait, Pion includes users of the receiver type to cover implicit formatting calls |
| A private named `use`, private `mod` or stable `impl` header with known consumers in a head index | The [indexed functions and methods in its scope](verify.md#choose-test-targets) |
| A changed line outside every definition with no resolved scope | The crate runs all its tests, and so do its dependents |
| A file is missing from the index or has no matching Git line diff, as with an untracked file | Same, except for independent integration targets |
| An item is defined inside a function body (a mock in a test) | It belongs to that function: it cannot be named from outside |
| A blank line or comment is added between items | Ignored |

The receiver links and per-definition fallback are available in v0.2.0.
These links use source from the indexed revision. They can include tests
that mention the type without using the implementation. A substituted type,
an unresolved import or a call through code missing from the index can
still hide a dependency. A path through a type in `test_paths` records
this inference. Use a full run to [audit the selection](#checking-the-selection).

### API scenarios (`--scenarios`)

A scenario file is a list of steps with a `request:` that has a `method:` and
a `url:` (the format [muon](https://github.com/quantum-box/muon) runs).

- A REST request is matched against the routes registered in the source as
  `.route("/path", get(handler))`. A string literal bound to a constant in the
  same file also works when the reference graph resolves that constant. The
  scenario is selected when a handler it requests reaches a changed definition.
- A GraphQL request is matched by name: a top-level field `createFeature` is
  taken to be served by every method called `create_feature`.
- A request that matches no route makes the scenario *untraced*: it is
  selected whenever its crate is affected at all.
- When the crate under test runs all its tests, all its scenarios run too.

With `--format json`, the plan includes `scenario_diagnostics` when any
scenarios are untraced. Each entry records a reason, the method and path
when available, and the scenario files affected. Paths omit the scheme, host,
query and fragment. Results include scenarios skipped by this change and are
ordered by the number of distinct files per reason. Missing GraphQL resolvers
include the field name, and incomplete requests preserve any fields read.
Files that cannot be read and plans without a reference graph also have their
own reasons. The GitHub summary and `pion space --plan` show these diagnostic
groups alongside the selection.

## Reference levels for function-body edits

The `--min-level` flag defaults to `all`, which keeps all reference paths.
`runtime` drops paths that reach a test only through OpenAPI metadata,
such as a handler in
`#[openapi(paths(...))]` or a registered router used solely through
`get_openapi()`. It keeps paths through router registrations that can
serve a request. `direct` also drops paths that require a recognized
`OpenApiRouter.routes(routes!(...))` registration. It can miss tests that only
reach a changed handler through HTTP dispatch, so use it for comparison
against a full run. Unknown Rust syntax and references pion cannot classify
keep their original behavior.

Both refinements require `--scip-revision base` with a matching SCIP and
changes strictly inside function bodies on both revisions. Other changes,
compiler-recorded references, and plans with scenarios use `all`. Normal
crate-level fallbacks still apply. This is static evidence about references
and does not prove that a test executes a particular branch.

```sh
cargo pion plan --base "$BASE" --head "$HEAD" --scip "$SCIP" \
  --scip-revision base --min-level runtime --format json > plan.json
cargo pion audit --plan plan.json --junit full-results.xml
```

## Checking the selection

Static analysis can miss dependencies introduced by macros, reflection, or
global state. At the default reference level Pion checks each production
definition independently. When one reaches no test or scenario, Pion runs its
crate and Cargo dependents in full, even if another edit selected tests.
The plan reports `no_runnable_references` and retains any traced paths. Configure
nextest to write a JUnit report for your full-suite
CI run. For the example below, add this to `.config/nextest.toml`.

```toml
[profile.ci.junit]
path = "junit.xml"
```

```bash
cargo pion plan --base "$BASE" --scip target/pion/index.scip --format json > plan.json
cargo nextest run --profile ci
cargo pion audit --plan plan.json --junit target/nextest/ci/junit.xml
```

`audit` lists the tests that failed in the full run but were not selected,
and exits with status 1 when there are any.

Prefer nextest JUnit for a plan that selects integration targets. Its
`classname` identifies the package and executable. Plain libtest logs only
identify the executable, so package-specific counts can be incomplete.

When the full run uses `cargo test` instead of nextest, pass its output with
`--libtest`. A CI job log works as it is; with GitHub Actions the failed jobs
are enough, since only failures can be misses:

```bash
gh run view "$RUN_ID" --log-failed > failed.log
cargo pion audit --plan plan.json --libtest failed.log
```

## Benchmark

This earlier comparison simulated changes to 300 randomly sampled lines in a
workspace with 172 crates and about 16,000 tests.

| | rust-analyzer index | compiler records |
| --- | --- | --- |
| Changes that could be narrowed | 295 of 300 | 288 of 300 |
| Tests selected for a change in non-test code: median | 5 | 9 |
| ... 75th percentile | 65 | 70 |
| ... 90th percentile | 328 | 487 |
| ... worst case | 4,779 | 3,292 |
| Changes in non-test code that reach no test | 86 of 222 | 61 of 220 |
| API scenarios selected, median of 178 | 46 | 35 |
| Crates the crate-level plan would run in full, median | 6 | 6 |

The compiler records selected more tests in this line sample. The counts
predate the per-definition fallback. See the [public workspace benchmarks](benchmarks.md)
for replays of known regressions, including mixed edits in serde_json.
