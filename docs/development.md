# Building and contributing to easypp

[Documentation index](README.md)

## Experimental macOS and Windows support

The native CI jobs check missing compiler diagnostics, compiler output,
and which sources rebuild after a header edit. They also exercise project
creation, static and shared libraries, no-op rebuilds, running C and C++
programs, test reporting, and clean builds in both Debug and Release.
Use Apple Clang from the Xcode
Command Line Tools on macOS. On Windows, install
`mingw-w64-ucrt-x86_64-gcc` in MSYS2 and put the UCRT64 `bin` directory on
`PATH`. Set `CC=gcc` and `CXX=g++` if another compiler takes precedence.
`CC` and `CXX` may carry driver arguments, as in `CXX="zig c++"`.
Build easypp itself with stable Rust using `cargo install --locked --path .`.

Start with `easypp new hello`, then use `easypp build`, `easypp run`, and
`easypp test` from the generated directory. Debug builds on these two hosts
use debug symbols with sanitizers disabled. Windows also uses in-memory
dependency discovery, while normal incremental compiler output is reused.

Use `--linkage shared` on `build`, `run`, `test` and `install` for macOS dylibs or
Windows DLLs. See [Shared libraries](build.md#shared-libraries) for output paths.

Run `easypp install --release` to create a [runnable folder](build.md#installing-a-project)
in `install/`. Move the whole folder and start a program from `bin/`. On
macOS, keep `install_name_tool` and `codesign` available for relocating
external dylibs.

Linux remains the supported host for system-wide installation, HPC, CUDA,
and embedded or cross-compiled targets. External
package and desktop framework combinations are outside the native smoke
test matrix.

## Building easypp

```sh
cargo install --locked --path .
```

The [code map](../CODEMAP.md) covers the Cargo workspace, how commands reach the
build engine, and where to make changes.

Use `cargo test -p easypp-build` to test the build engine on its own.
Run `cargo test` from the repository root after installing the dependencies
listed in the [CI workflow](../.github/workflows/ci.yml). The catalog test
copies projects into temporary directories and builds them from scratch.
It skips examples whose optional providers are unavailable. Use
`--nocapture` to see which examples ran. The Conan example installs the dependencies
recorded in its manifest, so a fresh Conan cache may need network access.
Check out the [example catalog](https://github.com/tcanabrava/easypp-examples)
at `../easypp-examples`, or point the tests at another checkout using
`EASYPP_EXAMPLES_DIR`.
[Cargo's configuration](../.cargo/config.toml) sets `EASYPP_CACHE_DIR`, so tests and
`cargo run` keep their [toolchain cache](build.md#toolchain-cache) in `target/`.
Use `cargo test -- --include-ignored` to also run the focused integration
tests that require additional tools.
The Linux shared-library installation test for build plugins uses CMake,
Python 3, pkg-config and patchelf.
One test makes [random edits](../tests/cli/random_edits.rs) to a small project and
checks the program after every incremental build. After changing dependency
tracking, try more edits and other sequences:

```sh
EASYPP_STRESS_SEED=7 EASYPP_STRESS_STEPS=300 cargo test --release --test cli random_edits
```

The main CI test job keeps its ccache and Zig caches between runs. Without
them, most of the test time goes to compiling the same Qt fixtures and Zig's
C and C++ libraries again.

The Linux CI job checks its required tools and pkg-config modules before
running tests that can skip unavailable integrations locally. To exercise
the schema generators, run `cargo test --locked --release --test cli schema::`
with `protoc`, `protoc-gen-c`, `grpc_cpp_plugin`, `gdbus-codegen`, CMake and
Ninja on `PATH`. Check the libraries with
`pkg-config --print-errors --exists protobuf libprotobuf-c grpc++ gio-2.0`.
The two protoc plugins and `gdbus-codegen` reject `--version`, so the tests
locate the executables and run them on sample inputs.

One of the `libraries::` tests links real libraries that share an include
folder, such as GStreamer, libnl and apr-util. It skips the packages that are
not installed.

To include the Windows zlib example on Linux, install the
[MXE prerequisites](https://mxe.cc/#requirements) and point `MXE_ROOT` at a
trusted checkout. For example, from the Easypp repository root, run

```sh
git clone --depth 1 https://github.com/mxe/mxe.git ../mxe
export MXE_ROOT="$(cd ../mxe && pwd)"
cargo test --locked --release --test cli examples::examples_build_and_pass_their_tests -- --exact --nocapture
```

The first run can build the MinGW toolchain and zlib from source. The
catalog cross-compiles `windows-version` for `x86_64-w64-mingw32.static`
and repeats the build with `--no-provision`. It does not execute the
Windows binary. To reuse a prepared SDK without authorizing recipe builds,
put its `usr/bin` on `PATH` and leave `MXE_ROOT` unset. See the
[MXE platform guide](platforms.md#cross-compiling-for-windows-with-mxe).

With the prepared SDK, Wine and `wineserver` on Linux, run this optional
smoke test from the repository root. It uses `mktemp` for the project and
Wine prefix, so you can set `TMPDIR` to a directory with more space.

```sh
cargo build --locked --release
PATH="$PWD/target/release:$PATH" bash .github/scripts/installed-smoke.sh mxe
```

The test builds with `--no-provision`, copies only `version.exe` into a
directory with a space in its name and removes the producer tree. It checks
that the executable exits successfully under Wine and prints the zlib
version reported by the target's `pkg-config`.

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

### Windows MSVC checks

The Windows MSVC job unpacks the Microsoft CRT and Windows SDK with a pinned
`xwin`, then cross-builds the MSVC fixtures and, once the pinned catalog
revision contains it, the Windows example. It does not execute the produced
`.exe`. To run the same checks locally, install Clang, `llvm-ar` and
`lld-link`, and point `XWIN_CACHE_DIR` at the directory holding `splat`:

```sh
cargo install xwin
xwin --accept-license splat --output "$PWD/xwin/splat"
XWIN_CACHE_DIR="$PWD/xwin" cargo test --locked --release --test cli msvc -- --include-ignored
```

The tests locate the SDK through the same lookup easypp uses, so a missing SDK
is reported as an unavailable prerequisite rather than a build failure. See the
[MSVC platform guide](platforms.md#cross-compiling-for-windows-with-msvc).

### ReFrame checks

The ReFrame job runs independently of the main Linux suite. It checks that
the runner is on `PATH` because some integration tests skip live execution
when the runner is missing. To run both the CLI and runner tests locally
on Linux, use the same pinned version as CI.

```sh
pipx install reframe-hpc==4.11.1
export PATH="$(pipx environment --value PIPX_BIN_DIR):$PATH"
reframe --version
cargo test --locked --workspace "reframe::" -- --include-ignored
```

### Documentation checks

The Documentation job runs independently of the full Linux build. It requires
Doxygen, [MrDocs 2026.11.10](https://github.com/cppalliance/mrdocs/releases/tag/2026.11.10),
Qt 6 QDoc, Qt Core headers discoverable by pkg-config, and Sphinx
with Breathe in the active Python 3 environment. To run the same checks
locally from the repository root, use the following commands.

```sh
cargo test --locked --test cli "documentation::" -- --include-ignored
PATH="$PWD/target/debug:$PATH" bash .github/scripts/installed-smoke.sh documentation
```

The CLI tests exercise MrDocs with headers alone and with Easypp's compilation
database. They skip these cases locally when `mrdocs` is missing from `PATH`.
CI checks that `PATH` selects the pinned executable and runs
`mrdocs --version` in the same step as the tests.
The installed command check builds Life, Asio KV and Qt Tasks documentation from fresh copies
of the pinned catalog. It also builds the Life and Qt Tasks test references.
It checks rendered code from tests, C++ symbols, linked files and local anchors.
The only anchor exception is Doxygen's generated alphabet shortcuts on short
member lists, where the corresponding letter headings can be absent.
