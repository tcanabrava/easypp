# easypp-core

The conventions every other crate agrees on: what an easypp project looks
like on disk, which compiler builds it, and how generated files are written.
This is the bottom of the workspace and depends on no other easypp crate.

It focuses on

- **Project layout.** `layout` finds the project root, names the `src/`
  folders and holds the project lock. `project_config` reads `easypp.conf`.
- **Source text.** `source` classifies files by language and scans them for
  includes. `cond` and `inactive` decide which includes are switched off.
- **Toolchains.** `toolchain` chooses compilers and flags, `cross` describes
  other targets, and `compiler_cache` selects ccache or sccache. `options`
  carries the choices of one invocation, including the build directory.
- **Files and processes.** `generated` publishes files in one rename, so
  readers never see a partial one. `process`, `parallel` and `foreground`
  look up, run and wait for programs.

Code belongs here when several crates need it and it knows nothing about
libraries, targets or build plans. Mapping a header to a library is the job of
[easypp-deps](../deps/README.md). Turning folders into targets is the job of
[easypp-build](../build/README.md).

```sh
cargo test -p easypp-core
```

[Code map](../../CODEMAP.md) · [How builds work](../../docs/build.md#how-it-works)
