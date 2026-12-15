<h1 align="center">
  <img src="docs/pion-banner.svg" alt="pion" width="1120">
</h1>

<p align="center"><strong>Test impact analysis for Rust workspaces</strong></p>
<p align="center">Turn a Git diff into a plan for the crates, tests, and API scenarios it can affect.<br>See why each was selected.</p>

<p align="center">
  <a href="https://github.com/quantum-box/pion/actions/workflows/ci.yml"><img src="https://github.com/quantum-box/pion/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI status"></a>
  <a href="https://github.com/quantum-box/pion/releases/latest"><img src="https://img.shields.io/github/v/release/quantum-box/pion?color=7c5cbd" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-45516b" alt="MIT license"></a>
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#vision">Vision</a> ·
  <a href="docs/usage.md">Usage guide</a> ·
  <a href="docs/ci.md">GitHub Actions</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

## Quick start

Install the [prebuilt CLI](https://github.com/quantum-box/pion/releases) on Linux
(x86-64 or arm64) or macOS (Apple silicon). The installer checks the release
archive against `SHA256SUMS`.

```sh
curl -fsSL https://raw.githubusercontent.com/quantum-box/pion/v0.2.0/scripts/install.sh \
  | PION_VERSION=v0.2.0 sh
```

From a Git checkout of your Rust workspace, compare the working tree with
`origin/main`. This uses the Cargo dependency graph.

```sh
cargo pion plan --base origin/main
```

Add a rust-analyzer SCIP index to narrow the plan to individual tests. Pass
`--scenarios` with your scenario directory to include API tests.

```console
$ rustup component add rust-analyzer
$ cargo pion index
$ cargo pion plan --base origin/main --scip target/pion/index.scip \
    --scenarios api/tests/scenarios
1 changed file(s), 2 crate(s) and 1 scenario(s) to test

fx-auth (1 test(s))
  test: tests::rejects_expired_token
  reaches: fx-core::token/impl#[Token]is_expired().

fx-core (1 test(s))
  test: token::tests::token_roundtrip
  reaches: fx-core::token/impl#[Token]is_expired().

api/tests/scenarios/sign_in.yaml
  fx-api::sign_in_handler(). reaches fx-core::token/impl#[Token]is_expired().
```

Output from changing `Token::is_expired` in the [example workspace](tests/fixtures/workspace).

## How it works

| Scope | How pion selects it |
| --- | --- |
| **Crates** | Follows Cargo dependencies from changed files and dependency updates. |
| **Tests** | Traces references from a changed definition back to the tests that reach it. Use SCIP or references captured during compilation with `pion-rustc`. |
| **API scenarios** | Maps requests to handlers and follows the same reference graph. |

When pion cannot narrow an affected crate to individual tests, it selects the
whole crate and explains why. Plans can feed [nextest](https://nexte.st), plain
`cargo test`, GitHub Actions matrices, or your own scripts through JSON.
[See the output formats](docs/usage.md#output-formats).

## Vision

Pion aims to make the impact of a code change visible across a large workspace.
Starting from a Git diff, developers should be able to follow semantic
dependencies through definitions, data inputs, and runtime entry points to the
checks that protect the affected behavior. Pion Space should make those paths
explorable during code review.

As CI adds integration suites and formal verification jobs, the same graph
should help decide what to run and what results to return first. The goal is
to connect checks to their code, models, and specifications so that every
selection can be explained. Where dependencies are uncertain, Pion should
surface the uncertainty, run a broader set of checks, and audit its
selection against full runs.

[Read the design vision in Japanese](docs/design.md#ビジョン).

## GitHub Actions

```yaml
- uses: quantum-box/pion@v0.2.0
- run: cargo pion plan --base "$BASE_SHA" --format github-output >> "$GITHUB_OUTPUT"
  id: plan
```

Fetch enough Git history to resolve `BASE_SHA` and set it to the revision you
want to compare against. The [CI guide](docs/ci.md) shows how to plan once,
fan out the selected tests, and reuse compiler references from an earlier run.

## Explore the workspace in 3D

Run `cargo pion space` or pass a saved plan with `cargo pion space --plan plan.json`.
Open `target/pion/space.html` to browse Cargo dependencies, trace paths between
crates, and drill into files and references. [See the workspace map options](docs/usage.md#explore-a-workspace-in-3d).

## Review dependencies and tests

With a [source build](docs/usage.md#from-source), follow a function to its
dependents, Rust tests and API scenarios. Find a test whose removal would
leave functions without a known Rust test path. Inspect a cycle and try
removing an edge without editing the code.

```sh
cargo pion index
cargo pion insights --scip target/pion/index.scip --history 100
cargo pion space --scip target/pion/index.scip --history 100
```

Open **設計レビュー** in Pion Space, or select an underlined line number in
the source viewer. The [review guide](docs/usage.md#review-dependencies-and-tests)
explains the views. [Reviewing a change](docs/quality.md) adds architecture
rules, earlier snapshots, mutation results, runtime calls and verification
jobs. Only the explicit experiment commands run the test suite.

## Checking the selection

In an earlier benchmark across 300 sampled lines in a 172-crate workspace, the median
simulated change to non-test code selected **5 tests with SCIP** and **9 with
compiler references**. [Benchmark details](docs/usage.md#benchmark).

The [public benchmarks](docs/benchmarks.md) compare Pion with path rules on
ripgrep, regex, clap, Crossbeam, and serde_json. They cover single commits
and cumulative diffs, regression detection, and index reuse. In three
[replays on Crossbeam and serde_json](docs/benchmarks.md#three-upstream-regressions),
paths plus downstream crates selected **947 tests**, SCIP **159**, and
compiler references **144**. All three methods caught the three failures.
The [timings](docs/benchmarks.md#what-the-savings-cost) include planning
costs, which can offset the time saved by running fewer tests. The
[v0.2.0 release binaries](docs/benchmarks.md#release-binaries-on-apple-silicon)
also caught all three failures on Apple silicon.

pion is early-stage. Keep a full-suite run in CI and use `cargo pion audit`
to find failures the plan missed. [Audit a full run](docs/usage.md#checking-the-selection).

## Contributing

Bug reports and pull requests are welcome. See [Contributing](CONTRIBUTING.md)
for the local checks and what to include in a selection report.

## License

[MIT](LICENSE)
