# easypp code map

[Review tracker](REVIEW-PLAN.md) · [Compatibility contract](docs/compatibility.md) · [Development and test setup](docs/development.md)

The root `easypp` crate parses commands and chooses when to discover, build,
and launch a project. [Command definitions](src/cli.rs) · [Command dispatch](src/main.rs)

## Crate dependencies

Each arrow points from a crate to a direct workspace dependency.
The CLI depends on `easypp-hpc` and `easypp-experiments` only on Linux.
Their outgoing edges are Linux-only too.

```mermaid
flowchart TD
    cli["easypp · CLI"]
    build["easypp-build · discovery and compilation"]
    deps["easypp-deps · libraries and code generators"]
    provision["easypp-provision · package managers and source dependencies"]
    core["easypp-core · project and toolchain conventions"]
    experiments["easypp-experiments · batch jobs and provenance"]
    hpc["easypp-hpc · environment modules and Slurm"]
    packaging["easypp-packaging · CMake and installation"]
    platforms["easypp-platforms · firmware and kernel modules"]
    runner["easypp-runner · program and test execution"]
    cli --> build & deps & core & hpc & platforms & experiments & packaging & runner
    runner --> build & core & deps
    packaging --> build & core & deps
    experiments --> build & core & hpc & provision
    build --> deps & core
    deps --> core & provision
    provision --> core
    hpc --> core & deps
    platforms --> build & core
```

| Crate | Start here |
| --- | --- |
| [`easypp-core`](crates/core/README.md) | `layout` finds and locks the project root. `source` classifies files and scans source text. `options` selects build directories, and `toolchain` chooses compilers and flags. [Crate modules](crates/core/src/lib.rs) |
| [`easypp-provision`](crates/provision/README.md) | `dependency` prepares Git and local sources alongside Conan, vcpkg, and Spack metadata. `git` fetches single revisions for source dependencies and the example catalog. [Crate modules](crates/provision/src/lib.rs) |
| [`easypp-deps`](crates/deps/README.md) | `system` maps headers to libraries and flags, and `cmake` reads installed CMake targets. `scripted` runs the [Lua scripts](assets/generators/) that describe code generators. [Crate modules](crates/deps/src/lib.rs) |
| [`easypp-build`](crates/build/README.md) | `project` discovers targets and dependencies. `builder` creates and executes the build plan. `cache` stores discovery results. [Crate modules](crates/build/src/lib.rs) |
| [`easypp-runner`](crates/runner/README.md) | `Stage` keeps executables, libraries, and generated data available across rebuilds. `testrun` shares staging and reports between native tests and the [ReFrame adapter](crates/runner/src/testrun/reframe.rs). [Runtime and debugging](crates/runner/src/lib.rs) |
| [`easypp-packaging`](crates/packaging/README.md) | CMake export and native installation use the same library metadata and header selection. [Crate modules](crates/packaging/src/lib.rs) |
| [`easypp-platforms`](crates/platforms/README.md) | `firmware` builds board images. `kernel` delegates module builds to Kbuild and assembles the QEMU kernel-test guest. [Crate modules](crates/platforms/src/lib.rs) |
| [`easypp-experiments`](crates/experiments/README.md) | `submit` freezes inputs and schedules work. The worker, history, and archive modules handle the job lifecycle. [Crate modules](crates/experiments/src/lib.rs) |
| [`easypp-hpc`](crates/hpc/README.md) | `hpc` replays project environment settings and `easypp.lock`. `discovery` checks headers and tools against the active stack, then probes candidate modules. `slurm` manages allocations, builds on one task, and generates or reuses the project launcher. [Crate modules](crates/hpc/src/lib.rs) |

## From command to executable

1. **Dispatch.** In [main.rs](src/main.rs), `run` and `run_action` parse options
   and coordinate the project lock. `select_targets` chooses components and
   executables before `run_action` selects dependency and generator modes.
   [Invocation environment](src/invocation_env.rs)
   loads `.env` and `--env` before toolchain detection. A native
   `run` releases the lock before starting Slurm so the build step can acquire
   it. Ranks with a prepared executable bypass the lock.
   `clean` and `fmt` take the same lock and skip compiler and dependency
   discovery.
2. **Discovery.** [`dependency::prepare`](crates/provision/src/dependency.rs)
   checks the source update journal, resolves Git and local dependencies
   for the selected environment and applies their options. The CLI, watcher
   and toolchain checks pass this same configuration to `dependency::configure`
   for package selection. Native HPC builds replay pinned modules between
   those steps so Lmod can see the project's vendored headers. The CLI
   installs missing or stale dependencies when allowed.
   Lmod searches for remaining requirements using the same managed packages
   as the build. Without package overlays, the [header probe](crates/hpc/src/discovery.rs)
   and native build can share the [host snapshot](crates/deps/src/system/discovery.rs).
   [`project::load_selected`](crates/build/src/project.rs) handles
   [project generators](crates/build/src/builder/generator_hook.rs) before
   opening the optional discovery cache and calling `discover`. Their jobs
   become the same steps as those of the built-in generators, and the plan of
   the script is saved in the discovery database. Discovery turns
   `src/libs`, `src/bin`, `src/tests`, and
   `src/thirdparty` into a `Project`, classifies includes as project or
   system dependencies, and computes library order.
3. **Build.** [`builder::build_targets`](crates/build/src/builder.rs) creates a
   [`BuildPlan`](crates/build/src/builder/plan.rs), runs built-in generators,
   writes `compile_commands.json` and schedules [compiler jobs](crates/build/src/builder/compile.rs).
   The plan checks output ownership before generation and supplies external
   inputs to [watch](src/watch.rs). [Generator steps](crates/deps/src/codegen.rs)
   identify the tool separately from its display label and describe all outputs.
   The [job runner](crates/build/src/builder/jobs.rs) collects diagnostics and
   records successful invocations. For `--frozen`, `build_with_report` in
   [main.rs](src/main.rs) checks the [expected report](crates/build/src/report.rs)
   before building and rechecks test inputs afterward.
4. **Launch.** `run_bin` and `run_tests` stage local executables before
   releasing the project lock. The test runner keeps the stage alive while
   it runs tests in parallel, enforces timeouts, and captures output and exit status.
   Firmware runs use the same [temporary directory helper](crates/core/src/generated.rs)
   to keep private image copies available to QEMU or the flasher.
   [Run and test dispatch](src/main.rs) · [Test runner](crates/runner/src/testrun.rs)

## Tracing an incremental build

Start with `easypp build --explain` in the same profile and linkage as the
original build. [`Options::cache_dir`](crates/core/src/options.rs) accounts for
the environment, shared linkage and cross target. `Options::dir` adds the
profile, for example `build/shared/release`. The compilation database stays
at the project root.

| Question | Where to look |
| --- | --- |
| Which headers did discovery see? | [`IncludeIndex` and `IncludeTimes`](crates/build/src/cache.rs) track source scans, search paths and literal `__has_include` checks. Unix can persist discovery in `easypp.db` under the cache directory. Windows uses in-memory discovery. [Macro probes](crates/build/src/project/include_probe.rs) use `macro-includes.json` under the profile directory. |
| Why did an object rebuild or stay stale? | [`compiler_job`](crates/build/src/builder/compile.rs) reads the [depfile](crates/core/src/depfile.rs). [`Freshness::compiler_up_to_date` and `check_freshness`](crates/build/src/builder.rs) compare commands, outputs and inputs against `.easypp-stamps` beside the outputs. Check [symlink times](crates/core/src/process.rs) and, on Unix, file identities when an SDK tree moves. |
| Why did the linker run or skip work? | Trace [`link`](crates/build/src/builder.rs) into [`link_inputs`](crates/deps/src/system.rs) and [linker scripts](crates/deps/src/system/scripts.rs). Include driver arguments, environment flags and explicit search paths. [Shared output formats](crates/build/src/builder/shared.rs) select ELF, Mach-O or PE conventions. |
| Why does a client inherit a flag? | Compare [include visibility](crates/build/src/project/includes.rs), [consumer probes](crates/build/src/project/include_probe.rs) and [ABI checks](crates/build/src/project/abi.rs) with [package metadata](crates/packaging/src/package.rs) and the [CMake ABI checks](crates/packaging/src/abi.cmake). Static consumers may need a private library at final link time. |

## Where to make changes

| Area | Entry points |
| --- | --- |
| CLI options, project creation and catalog | [Clap arguments](src/cli.rs) · [Project templates](project-templates/default/) · [Template installation](src/project_templates.rs) · [Catalog settings and revision](src/template_catalog.rs) · [Options command](src/project_options.rs) · [Job commands](src/jobs.rs) |
| Diagnostics and API documentation | [`info --check` compiler probes](src/doctor.rs) · [Build hints](crates/build/src/hints.rs) · [Doxygen, MrDocs, QDoc and Sphinx](src/documentation.rs) |
| Folder conventions and source scanning | [Layout and locking](crates/core/src/layout.rs) · [Project configuration](crates/core/src/project_config.rs) · [The dependencies table](crates/core/src/project_config/dependencies.rs) · [Source classification](crates/core/src/source.rs) · [Preprocessor conditions](crates/core/src/cond.rs) · [Switched-off includes](crates/core/src/inactive.rs) · [Project options](crates/core/src/project_config/options.rs) · [What options leave out](crates/core/src/project_config/unused.rs) · [Where options are used](crates/core/src/project_config/usage.rs) · [Macro names in text](crates/core/src/macro_names.rs) · [Macro includes](crates/core/src/include_macros.rs) · [Module declarations](crates/core/src/module_scan.rs) |
| Generated files and concurrent writers | [Publication helpers](crates/core/src/generated.rs) · [Unix](crates/core/src/generated/unix.rs) · [Windows](crates/core/src/generated/windows.rs) · [Linux and GPFS locks](crates/core/src/generated/locking.rs) |
| Header-to-library resolution | [`System::resolve` and dependency flags](crates/deps/src/system.rs) · [Names suggested by a header's path](crates/deps/src/system/header_names.rs) · [Packages that share an include folder](crates/deps/src/system/exports.rs) · [Compiler and pkg-config discovery](crates/deps/src/system/discovery.rs) · [Shared toolchain cache](crates/deps/src/system/host_cache.rs) |
| Dependency provisioning | [Manager selection](crates/provision/src/dependency.rs) · [Git and local sources](crates/provision/src/dependency/sources.rs) · [Source build plugins](crates/provision/src/dependency/plugins.rs) · [Adding a Git library](crates/provision/src/dependency/git_source.rs) · [Git transport](crates/provision/src/git.rs) · [Conan](crates/provision/src/conan.rs) · [vcpkg and Spack](crates/provision/src/dependency/manifests.rs) |
| Code generators (Qt, QML, KConfig, D-Bus, Wayland, translations, GResource, GSettings, Flex/Bison, gettext, Protobuf, SOAP) | [Steps, what they wait for and output roles](crates/deps/src/codegen.rs) · [Packages of generated code, what scripts learn about a build, and where commands run](crates/deps/src/codegen/generator.rs) · [Per-component inputs and plan](crates/deps/src/codegen/inputs.rs) · [Tool lookup and install hints](crates/deps/src/codegen/tools.rs) · [Running generators](crates/build/src/builder/plan.rs) · Lua scripts in `assets/generators` for [Flex and Bison](assets/generators/grammar.lua), [GLib](assets/generators/glib.lua), [gettext](assets/generators/gettext.lua), [Protobuf and gRPC](assets/generators/protobuf.lua), [Wayland](assets/generators/wayland.lua), [KConfig](assets/generators/kconfig.lua), [SOAP](assets/generators/soap.lua), [moc, uic, rcc and QML](assets/generators/qt.lua), [Qt D-Bus](assets/generators/dbus.lua), [Qt translations](assets/generators/translations.lua) and [Qt shaders](assets/generators/shaders.lua) · [Running the Lua scripts of easypp and of installed libraries](crates/deps/src/scripted.rs) · [The installed GSettings cache](crates/deps/src/gsettings.rs) |
| Compiler flags, linkage, and compiler caches | [Toolchain selection and compiler option parsing](crates/core/src/toolchain.rs) · [Compiler commands](crates/build/src/builder/compile.rs) · [Linking](crates/build/src/builder.rs) · [ccache and sccache selection](crates/core/src/compiler_cache.rs) |
| C++ modules, header units, CUDA and HIP | [C++ module graph](crates/build/src/modules.rs) · [Module and header-unit compilation](crates/build/src/builder/compile.rs) · [CUDA toolkit and architecture selection](crates/build/src/cuda.rs) · [AMD HIP toolkit discovery](crates/build/src/hip.rs) |
| Linux cross targets, firmware, and Linux kernel modules | [Linux sysroot and QEMU user mode](crates/core/src/cross.rs) ([target catalog](crates/core/src/targets.toml)) · [Firmware startup and linking](crates/platforms/src/firmware.rs) ([board catalog](crates/platforms/src/firmware/boards.toml), [board.toml resolution](crates/platforms/src/firmware/board.rs)) · [Kbuild and QEMU kernel tests](crates/platforms/src/kernel.rs) |
| Cross-compiling for Windows | [Target and driver selection](crates/core/src/cross.rs) · [MXE provisioning](crates/provision/src/dependency/mxe.rs) · [Qt tools of the SDK](crates/deps/src/codegen/tools.rs) · [DLLs and Qt plugins](crates/packaging/src/install/dlls.rs) · [Wine smoke check](.github/scripts/installed-smoke.sh) |
| Build reports and frozen builds | [Search paths, input snapshots and comparison](crates/build/src/report.rs) · [Report regressions](tests/cli/reports.rs) |
| Batch experiments | [Submission and worker](crates/experiments/src/lib.rs) · [Frozen inputs and workspace preparation](crates/experiments/src/snapshot.rs) · [Local supervisor](crates/experiments/src/local.rs) · [Array records](crates/experiments/src/records.rs) · [History](crates/experiments/src/history.rs) |
| Experiment storage | [Usage and cleanup](crates/experiments/src/storage.rs) · [Archive and restore](crates/experiments/src/archive.rs) |
| Slurm batch execution | [Scheduler commands](crates/hpc/src/slurm/batch.rs) · [Restarts and failed starts](crates/experiments/src/attempts.rs) · [Accounting](crates/experiments/src/accounting.rs) |
| HPC modules and Slurm | [Module discovery and replay](crates/hpc/src/hpc.rs) · [Slurm invocation](crates/hpc/src/slurm.rs) · [Launcher template](crates/hpc/src/run.slurm) |
| Package metadata | [Headers, CMake packages and pkg-config files](crates/packaging/src/package.rs) |
| SDK and runtime library identities | [ELF and format dispatch](crates/build/src/builder/library_identity.rs) · [Mach-O paths](crates/build/src/builder/library_identity/darwin.rs) · [Windows imports and exports](crates/build/src/builder/library_identity/windows.rs) |
| EasyBuild and Spack recipes | [Source archive, dependency lookup and recipe text](crates/packaging/src/recipe.rs) |
| Installation and rollback | [Prefix and XDG layout](crates/packaging/src/install.rs) · [Linux transaction](crates/packaging/src/install/transaction.rs) · [Ownership manifest](crates/packaging/src/install/transaction/manifest.rs) · [Folder installs](crates/packaging/src/install/folder.rs) · [Runtime DLLs](crates/packaging/src/install/dlls.rs) · [Dylib relocation](crates/packaging/src/install/macos.rs) |
| Editor integration, linting, and CMake export | [Watch loop](src/watch.rs) · [Format and lint](src/tools.rs) · [CMake export](crates/packaging/src/export.rs) |

## Tests and examples

- Unit tests live beside their implementation. Run one crate’s tests with
  `cargo test -p easypp-build` or pick another package name from the
  [workspace manifest](Cargo.toml).
- The [Linux CLI suite](tests/cli/main.rs) runs the built binary in
  [temporary projects](tests/cli/support.rs). For [rebuilds](tests/cli/incremental.rs),
  run `cargo test --locked --test cli incremental::` and
  [`random_edits`](tests/cli/random_edits.rs).
  Check [libraries](tests/cli/libraries.rs), [installation](tests/cli/install.rs)
  and [concurrent writers](tests/cli/writers.rs) for related behavior.
- [Native host tests](tests/native_host.rs) run on Linux, macOS and Windows.
  Run `cargo test --locked --test native_host` to exercise compiler diagnostics,
  selective rebuilds, shared libraries and relocation. The [visibility matrix](paper/eval/visibility/README.md)
  builds independent clients against native and CMake installs.
- The [example harness](tests/cli/examples.rs) uses `../easypp-examples` or
  `EASYPP_EXAMPLES_DIR`. Match [catalog.rev](catalog.rev) when reproducing CI.
  Check optional providers and the separate board tests before comparing counts.
- [CI](.github/workflows/ci.yml) separates the main Linux suite, beginner,
  documentation, ReFrame, native hosts and Nix. The [release workflow](.github/workflows/release.yml)
  runs on `v*` tags. See [installed checks](.github/scripts/installed-smoke.sh)
  and [upgrade checks](.github/scripts/upgrade-smoke.sh) for candidate testing.

Representative projects include [Conan JSON](https://github.com/tcanabrava/easypp-examples/tree/main/default/conan/conan-json),
[Qt QML modules](https://github.com/tcanabrava/easypp-examples/tree/main/desktop/qt/qt-qml-module), [KMines](https://github.com/tcanabrava/easypp-examples/tree/main/desktop/kf6/kmines),
[C++ header units](https://github.com/tcanabrava/easypp-examples/tree/main/default/cpp/header-units), [ARM64 userspace](https://github.com/tcanabrava/easypp-examples/tree/main/systems/qemu/qemu-cpp),
[firmware](https://github.com/tcanabrava/easypp-examples/tree/main/embedded/arm/firmware-ticker), [kernel dice](https://github.com/tcanabrava/easypp-examples/tree/main/systems/linux/kernel-dice),
and [HPC Mandelbrot](https://github.com/tcanabrava/easypp-examples/tree/main/hpc/cuda/hpc-fractal).
