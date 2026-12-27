# easypp-build

The build engine. It turns the folders of a project into targets, then
compiles and links only what changed.

It focuses on

- **Discovery.** `project` finds libraries, programs and tests from the folder
  layout and works out their dependencies from `#include` directives. `cache`
  remembers the results between builds.
- **Building.** `builder` creates the build plan, runs code generators,
  compiles, archives and links. It records a stamp for every output to decide
  what is out of date, and writes `compile_commands.json`.
- **Special sources.** `modules` orders C++ modules and header units, `cuda`
  finds the CUDA toolkit, and `unity` writes the runner for Unity tests that
  have no `main()`.
- **Explanations.** `hints` adds plain-language help to compiler and linker
  errors. `report` records a build so that `--frozen` can compare against it.

The engine stops once the outputs are on disk. Starting programs and tests is
the job of [easypp-runner](../runner/README.md), and installing or exporting
them is the job of [easypp-packaging](../packaging/README.md). Compiler
selection comes from [easypp-core](../core/README.md) and library flags come
from [easypp-deps](../deps/README.md).

```sh
cargo test -p easypp-build
cargo test --test cli incremental::
```

[Code map](../../CODEMAP.md#tracing-an-incremental-build) ·
[Incremental builds and caching](../../docs/build.md#incremental-builds-and-caching) ·
[Comparing build environments](../../docs/build.md#comparing-build-environments)
