# Using pion in CI

Run pion once, at the start of the workflow. Every other job reads what it
needs from that one plan.

```mermaid
flowchart TD
  R[("records of the base revision<br/>saved by an earlier run")] --> P
  D["git diff base..head"] --> P
  P["plan — pion runs here, once"]
  P -- "matrix" --> T["unit tests<br/>one job per selected crate"]
  P -- "scenarios" --> S["API scenario tests"]
  P -- "packages" --> O["any other job<br/>if: contains(packages, …)"]
  C["cargo check with pion-rustc<br/>the check the workflow runs anyway"] --> N[("records of this revision<br/>saved for later runs")]
```

## Why once

- The plan is one decision. If each job planned for itself, two jobs could
  disagree, and a failure would have to be traced through several plans.
- Planning is cheap but not free: it reads the records of the whole
  workspace. Doing that in a hundred jobs wastes the time it was meant to
  save.
- A job that only reads `needs.plan.outputs` needs neither pion nor the
  records, so most jobs stay exactly as they are.

## Reuse compiler records from the base revision

pion needs to know which definition refers to which. If it had to wait for
this revision to compile, it could not run first. So the plan uses the
records of the base revision: the ones an earlier run saved after its own
check. `--refs-revision base` tells pion that a changed line should be looked
up in the code as it was before the change.

Code that is new in the change is reached through the existing lines that
had to change to call it. A new item added between existing items falls back
to the whole crate.

The check with `pion-rustc` still runs, in its own job, and saves the records
of this revision for the runs that come after. It is not on the path to the
plan.

When upgrading from v0.1.x to v0.2.0, regenerate the base records with an
empty `PION_REFS_DIR` and a fresh Cargo target directory. The wrapper separates
same-named Cargo targets. Earlier records can be missing references when a
benchmark and a test shared a name. See [compiler records](usage.md#references-from-the-compiler)
for cache reuse and failure handling.

## GitHub Actions

Copy [`pion-plan.yml`](../.github/workflows/pion-plan.yml) to your repository's
`.github/workflows/` directory. Add the following caller in the same
directory. Change `main` if your repository uses another default branch.

```yaml
name: Test impact

on:
  push:
    branches: [main]
  pull_request:

permissions:
  contents: read

jobs:
  plan:
    uses: ./.github/workflows/pion-plan.yml

  tests:
    needs: plan
    if: github.event_name == 'pull_request' && needs.plan.outputs.packages != '[]'
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@11d5960a326750d5838078e36cf38b85af677262 # v4.4.0
        with:
          ref: ${{ needs.plan.outputs.head-sha }}
          persist-credentials: false
      - run: rustup toolchain install nightly-2026-06-04 --profile minimal
      - uses: taiki-e/install-action@43dc658ea8a4fa76c68a84c0acd17c34169b6e2a # v2
        with:
          tool: nextest
      - run: |
          args=(--workspace --locked --target x86_64-unknown-linux-gnu -E "$FILTERSET")
          if [[ -n "$EXTRA_FEATURES" ]]; then
            args+=(--features "$EXTRA_FEATURES")
          fi
          cargo +nightly-2026-06-04 nextest run "${args[@]}"
        env:
          FILTERSET: ${{ needs.plan.outputs.filterset }}
          EXTRA_FEATURES: ${{ join(fromJSON(needs.plan.outputs.features), ',') }}
```

On a default-branch push the reusable workflow runs a locked workspace check
to collect references. On a pull request it checks out the PR head and uses its
merge base with the target revision. The cache key includes that exact revision,
the compiler and Cargo versions, the Pion release, workspace path, target,
feature flags, and runner platform. Pion uses a cache only on an exact match
with a valid configuration file and record checksums. A missing, unavailable,
or unusable cache falls back to a crate-level plan, including on the first run
and on fork pull requests. Only the default-branch push job saves caches.
Keep credentials out of compiler inputs and cache contents.

Use the same workspace, toolchain, features, and target for recording and
testing. Set the matching `with` inputs on the `plan` job when changing the
test configuration. Set `configuration-id` to identify other inputs to your
build that affect Rust compilation. The dated nightly must have a published
wrapper in the Pion release pinned in the workflow. Projects with their own
compiler setup or dependency build steps can adapt the recording job.

In addition to the outputs below, the reusable workflow exposes `base-sha`,
`head-sha`, and `reference-mode` (`compiler` or `crates`). Set the `scenarios`
input and pass the `scenarios` output to your API test runner if you have one.

## What `--format github-output` writes

One `key=value` line per output, each value on one line:

| Output | Value |
| --- | --- |
| `any` | `true` when a test, scenario, or verification check is selected |
| `packages` | The selected crates, as a JSON array |
| `filtersets` | Crate → the nextest filterset for that crate, as a JSON object |
| `filterset` | One filterset for everything; empty when no test is selected |
| `features` | The features the selected crates need, as a JSON array of `<crate>/<feature>`; pass them to `--features` |
| `matrix` | `{"include":[{"package":…,"filterset":…,"features":[…]}]}` for `strategy.matrix` |
| `scenarios` | The selected scenario files, as a JSON array |
| `checks` | The selected verification check IDs, as a JSON array |
| `uncovered` | Changed files no rule covers, as a JSON array |

Guard the matrix job with the `packages` output. Plans with only scenarios
or verification checks set `any` to `true` and have no crate jobs.

Pass `--checks` in a custom planning step to select declared verification
jobs. A job can test membership with
`contains(fromJSON(needs.plan.outputs.checks), 'order-state-model')`.
Use the [verification manifest](usage.md#select-verification-jobs) to
declare the inputs and keep the verifier's invocation in the workflow.

An existing job for a single crate can use an expression such as
`contains(fromJSON(needs.plan.outputs.packages), 'auth')` to decide when to run.

## When there are no records for the base

The reusable workflow handles this automatically. In a custom workflow,
omit `--refs` when the base has no compatible records and pion selects whole
crates from the dependency graph.

## Check changes to the dependency graph

Build a report on the base revision with `cargo pion insights --scip
target/pion/index.scip --format json`. Save it outside the checkout, then
rebuild the index for the change with the same tooling and settings.
The [quality review walkthrough](quality.md) explains the matching rules.

```sh
cargo pion insights --scip target/pion/index.scip \
  --snapshot "$BASE_REPORT" --deny-regressions \
  --policy pion-policy.toml --deny-violations
```

Use a baseline generated by a version that records `quality.design`.
Supply matching `--checks` declarations on both sides to guard the
verification inputs too. For the narrower cycle and lost-test checks,
use `--deny-new-cycles --deny-lost-tests`.

Exit code 2 signals a finding after the report was produced. Inspect
unmatched rule endpoints, skipped files and the number of matched functions
when interpreting a clean result. Use a policy file from a trusted revision
if changes to the rules require separate approval.

Pion's pull request workflow runs `review --base "$base" --json-only
--deny-regressions` with its policy and verification manifest. The base
is the merge base of the PR and the checkout. Even if the gate fails,
the job summary lists the affected subjects, measurements and coverage
limitations. The full Rust suite remains mandatory.

Pion also checks its own standalone page. The workflow uses Node.js 24,
installs pinned development tools with `npm ci --ignore-scripts` and runs
`npm run typecheck` on the browser code, test and build scripts.
`cargo test --locked` builds an indexed fixture and checks the generated
review controls and scripts. `PION_SPACE_SMOKE_HTML` tells that test to
write a temporary copy with [TypeScript browser checks](../tests/browser/space.ts).
Production pages contain no test driver.

`npm run check:space` checks the four embedded JSON records against the
[types used by the page](../src/space/report.d.ts). Chrome then opens the
review, follows a test path to source, compares functions and records a
responsibility decision. The test also follows a selected test back to
the map and checks the graph. CI requires the success marker on the
document element. To repeat the test after `npm ci --ignore-scripts`,
run the following from the repository root with Chrome installed.

```sh
PION_SPACE_SMOKE_HTML="$PWD/target/pion-space-test.html" \
  cargo test --locked --test narrowing space_and_cli_agree
npm run check:space -- "$PWD/target/pion-space-test.html"
google-chrome --headless --window-size=1200,850 --dump-dom \
  "file://$PWD/target/pion-space-test.html" > target/pion-space-result.html
grep -q '<html[^>]*data-pion-review="passed"' target/pion-space-result.html
```

## Stage local checks before the full suite

[`verify`](verify.md) prints build scope, exact tests, deferred work and
execution times as JSON. For an early signal, run `--stage test --execute
--fail-fast`. For the final result, omit `--stage` and use `--execute
--audit-full`. Require a successful exit and `execution.complete`. Keep
the audit independent of saved test passes. Preserve the full-run result
when a job fails and inspect `execution.audit.missed` and `unverified`.
Do not share writable reuse directories between untrusted PR jobs and
trusted builds.

## Keep running everything somewhere

Selection from references can miss what they do not show. Run every test on
a schedule and compare, with `cargo pion audit`, the failures against the
plan for the same change. [Audit a full run](usage.md#checking-the-selection).

Pion's own CI uses a [shadow job](shadow-ci.md) to record missed failures and
compare elapsed time against the full nextest run.
