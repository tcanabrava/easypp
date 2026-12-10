# Building and contributing to easypp

[Documentation index](README.md)

## Building easypp

```sh
cargo install --path .
```

The [code map](../CODEMAP.md) covers the Cargo workspace, how commands reach the
build engine, and where to make changes.

Use `cargo test -p easypp-build` to test the build engine on its own.
Run `cargo test` from the repository root after installing the dependencies
listed in the [CI workflow](../.github/workflows/ci.yml). The test suite
copies every project under `examples/` into a temporary directory, builds it
from scratch, and runs its tests. The Conan example installs the dependencies
recorded in its manifest, so a fresh Conan cache may need network access.
Use `cargo test -- --include-ignored` to also run the focused integration
tests that require additional tools.

The beginner CI job also installs easypp into a temporary prefix. It uses
that executable to create, run, and test a new project, then runs the Conan
example with a fresh package cache. To repeat the smoke tests with your own
installed executable on PATH, run the commands below from the repository root.

```sh
bash .github/scripts/installed-smoke.sh student
bash .github/scripts/installed-smoke.sh conan
```

Run `cargo +nightly miri test` to check the unit tests that work with
Miri's default isolation. Keep using native `cargo test` for the
filesystem and database tests and for the CLI suite, which starts external
programs.
