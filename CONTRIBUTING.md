# Contributing to pion

pion uses the Rust toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml).
With Git and rustup installed, clone the repository and run the same checks as
CI from its root.

```sh
git clone https://github.com/quantum-box/pion.git
cd pion
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The pinned toolchain includes rust-analyzer. The integration tests use it to
build a real SCIP index of the [fixture workspace](tests/fixtures/workspace).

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
