# Contributing to pion

pion uses the Rust toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml).
Install Git, rustup and Node.js 24 with npm. Clone the repository and run
the checks from its root.

```sh
git clone https://github.com/quantum-box/pion.git
cd pion
npm ci --ignore-scripts
npm run typecheck
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The pinned toolchain includes rust-analyzer. The integration tests use it to
build a real SCIP index of the [fixture workspace](tests/fixtures/workspace).

## Change the offline map

Edit the TypeScript in [src/space](src/space) and the browser test in
[tests/browser/space.ts](tests/browser/space.ts). Keep markup and CSS in
the HTML templates. The JSON script tags hold data written by Rust.
The types in [report.d.ts](src/space/report.d.ts) describe those records.

Run `npm run typecheck` for quick feedback without a Rust build. The
browser scripts run in one page and share a scope. Use erasable TypeScript
and keep runtime imports out of the page so that it opens from disk.
[build.rs](build.rs) converts the browser sources when they change.
It writes the result under Cargo's `OUT_DIR`. A regular Cargo build
requires Node.js 22.13 or later and works without `node_modules`.

For a fast check of the generated page run
`cargo test --locked --test checks space_offers_the_design_review`.
Follow [the CI steps](docs/ci.md#check-changes-to-the-dependency-graph)
to check Rust's generated records against the page types and exercise
the result in Chrome.

## Report a selection problem

Open a [GitHub issue](https://github.com/quantum-box/pion/issues/new) with the
pion version, the exact command, and the base and head revisions. Include the
plan, the tests or scenarios you expected to see, and a minimal diff or sample
workspace. If you used SCIP or compiler records, say which revision they
describe and how you generated them.

## Change a selection rule

The [design notes](docs/design.md) describe the dependency and reference graphs.
The tests in [`tests/`](tests/) exercise crate selection, SCIP, compiler
records, and deployable changes. Add a focused regression case when changing
which tests pion selects or how it explains the selection.

pion keeps its dependencies small because it runs in CI alongside deployment
jobs. Explain why a new dependency is needed when proposing one.
