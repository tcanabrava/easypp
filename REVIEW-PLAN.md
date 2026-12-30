# Easypp 1.0 review tracker

**Next check** — Continue with [dead code and duplication](docs/architecture-review.md#phase-two-structural-simplification).
The release remains on hold. No 1.0 candidate has been qualified. The
[candidate steps](#qualify-the-linux-x86-64-candidate) follow once the
maintainer lifts the hold.

| Review status on 30 December 2026 | Revision |
| --- | --- |
| Local Linux review | `feature/project-options` after `fa5eec2`, including the dependency preparation fix |
| Last verified hosted baseline | [`cf6b210` · all seven jobs passed](https://github.com/tcanabrava/easypp/actions/runs/51422128865) |
| Development version and [example pin](catalog.rev) | `0.1.0` · [`eff5bad`](https://github.com/tcanabrava/easypp-examples/tree/eff5bad94c542fac8c9d6235840eb824e05a04d9) |

Use this file for current status. Keep detailed reproductions and historical
measurements in the [original plan](docs/1.0-plan.md). See the [code map](CODEMAP.md)
for source and test locations and the [compatibility contract](docs/compatibility.md)
for stable behavior. Track architecture findings and measurements in the
[architecture review plan](docs/architecture-review.md).

## How to resume

1. Check `git status -sb`, `git log -5 --oneline` and `catalog.rev`. Confirm
   the branch and exact CI revision before carrying forward a result.
2. Keep the CLI contract frozen. Work on a review branch, preserve local edits,
   and follow [AGENTS.md](AGENTS.md). For a defect, reproduce it, add a failing
   regression, fix the responsible layer and rerun the affected workflows.
3. Update the relevant box with the commit, platform and evidence. Record
   failures and the reason for any skip. Reopen checks affected by later changes.
   The boxes below distinguish development checks from release qualification.

## Local checks before a candidate

- [x] Exercise module replay with local tasks and simulated Slurm. See
  [architecture review item 8](docs/architecture-review.md#phase-two-results)
  for the reproduction, regression tests and limits of the check.
- [x] Check the [automation contract](docs/compatibility.md#command-line-automation)
  with an installed development build on Linux. Bare invocation printed help,
  `--release` alone failed, `test --list` left no build directory, an unmatched
  filter failed and `run` returned the program's exit code of 37. Build and
  test JSON used schema 1. A matching frozen build passed.
- [x] Run the installed student, grading, staging and Conan workflows.
  Grading covered a separate checkout with a passing submission, wrong
  answer, compiler error and modified test. Independent static and shared
  clients both returned the expected checksum after removing the producer.
  Boost.Multi and INQ CPU examples passed separately with a local INQ prefix.
- [x] Check [project options](docs/build.md#project-options) in a program
  with a separate library. Eleven runs covered defaults, saved values,
  temporary overrides, explicit and inherited profile selection, resetting
  a choice and clearing saved options with `clean`.
- [x] Review crate boundaries and reuse the prepared source graph for
  dependency options and package selection. Verify recovery diagnostics
  against a partial library manifest.
- [ ] Finish the dead code and duplication review, then reconcile source
  counts and deferred work.
- [ ] Compare the beginner and library author instructions with CLI help
  and error recovery. Review stable and experimental promises before
  lifting the freeze.
- [ ] When access returns, repeat discovery, replay, array reuse and the INQ
  consumer on Iris and Aion. Check per-rank modulefile reads on shared storage
  and run the CUDA example on a GPU allocation.

## Review work

- [x] **HIGH · Native toolchains.** At `17b95b0`, macOS 15 ARM64 with Apple
  Clang 17.0.0 passed 10 folder and 5 [native tests](tests/native_host.rs).
  Windows Server 2022 passed 8 folder and 7 native tests with MSYS2 UCRT64 GCC
  16.2.0 at `1618c6a`, and the same steps at `17b95b0`. The macOS job first exposed
  that `easypp info --check` always failed, because Apple's `ar` rejects
  `--version`. `ba478f8` fixed it. Native MSVC remains unqualified for C++
  projects.
- [x] **HIGH · Git transport.** The move from the Git CLI to `gix` in `94c724a`
  and `c1ad78e` ignored `http.sslCAInfo` and `http.proxy`, stopped after 30 seconds
  without a response, hid the cause of a failure and let `easypp deps install`
  wait for a login on the terminal. The [shared transport](crates/provision/src/git.rs)
  restores these behaviors on Linux, with an [HTTPS regression](tests/cli/dependency_managers.rs).
  The timeout was checked by hand with a 33-second response. The
  regression passed in hosted Linux CI at `1618c6a`. At `17b95b0`, the
  native macOS and Windows jobs fetched a catalog example over HTTPS. Custom
  certificates and proxies have not been run on either. `http.sslVerify=false` is
  still ignored, so those connections fail instead of skipping verification.
  `64bffcb` still ignored `http.<url>.*` settings, bypassing a proxy set for one
  host, and rejected SOCKS proxies. Both now match Git 2.56.1 in 21 local cases
  covering certificates, proxies, tokens and precedence.
- [x] **HIGH · Missing prerequisites.** A [throwaway branch](https://github.com/tcanabrava/easypp/actions/runs/51340714431)
  at `c7f86ff` removed one requirement from each hosted job except Nix. All six
  failed at the affected step and named the cause. The branch removed gSOAP from
  the Linux job, ReFrame, and MrDocs from `PATH`, and set a nonexistent `CXX` in
  the beginner, macOS and Windows jobs. Nix, left unchanged, passed.

  Test logs now print a `note:` for each unavailable tool, even when the test
  passes. At `f7236d4`, the hosted Linux job skipped only these examples.

  | Example | Missing in the Linux job | Other evidence |
  | --- | --- | --- |
  | `json-message` | Conan | The beginner job runs another Conan example with an empty cache |
  | `fmt-table` | vcpkg | Passed in an Arch container with vcpkg 2026-11-30 |
  | `zlib-checksum` | Spack | Passed in an Arch container with Spack `eb4beb0` |
  | `windows-version` | MXE | [Earlier local check](docs/1.0-plan.md#1-restore-confidence-in-ci) under Wine |

  The runner has no `nvidia-smi`, so the Zig CUDA test builds its program there but
  does not run it.
  An audit also found three tests that passed without running. CI now installs and
  checks the tools for both [SOAP tests](tests/cli/soap.rs) and the headers for the
  [kernel generator test](tests/cli/platforms.rs).
- [x] **HIGH · gSOAP C clients.** They failed to compile, because gSOAP needs GNU
  declarations and empty structs that the strict C flags reject. Its test hid this
  by probing `wsdl2h --version`, which gSOAP rejects. Native builds also never
  applied the intended `-w` to generated SOAP, Protocol Buffers and GDBus sources.
  With both fixed, the SOAP tests pass natively and through CMake in an Arch
  container with gSOAP 2.8.149, using Clang and GCC. They also passed in hosted CI
  at `1618c6a`.

- [x] **HIGH · Source scanning.** Small projects with unusual sources exposed three
  ways to lose a dependency or a file. An unmatched quote in inactive code, such as
  `#error You can't build this`, hid every later include when the file also had a
  block comment. A UTF-8 byte-order mark hid the first include or import. Sources
  ending in `.CPP` or `.C` were ignored, and now build as C++. `easypp run` also
  printed nothing when a signal killed the program. It now names the signal and
  still returns 1. See the [scanner](crates/core/src/source.rs) and
  [regressions](tests/cli/build_selection.rs). On Linux, 535 release tests,
  formatting, Clippy, the beginner walkthrough, native tests on stable Rust and the
  student and Conan checks passed. MrDocs, Breathe, ReFrame and SOAP tools were
  unavailable. Hosted CI passed at `f0b3219`.

  A comparison with Clang 23.1.7's own directive scanner agreed on about 41,000
  installed C and C++ files. It also exposed names ending in `R` before a string,
  now fixed.
- [x] **HIGH · Target platform.** The scanner always assumed Linux. A library included
  under `#ifdef _WIN32` or `#ifdef __APPLE__` was not linked when building for that
  system. [Conditions](crates/core/src/cond.rs) now follow `--target`, or the
  compiler in `CXX`, and cached scans record the platform. A file that defines or
  undefines such a macro itself is also handled. Zig builds for Windows and macOS
  cover this in a [regression](tests/cli/zig.rs), and the
  [native test](tests/native_host.rs) passed on Windows and macOS in hosted CI.
- [x] **MEDIUM · Other cross build outputs.** `--linkage shared` always failed with Zig,
  which rejects `--push-state`. Windows programs lacked `.exe` unless MXE built them,
  and Easypp deleted the `.pdb` that Zig wrote beside them. Packages for different
  targets overwrote each other. All are fixed. Shared Windows and macOS libraries
  cannot be built on another system, and Easypp now says so before compiling. See the
  [regressions](tests/cli/zig.rs).
- [x] **MEDIUM · Libraries in custom prefixes.** A program linked with a shared library
  found through `PKG_CONFIG_PATH` built, then failed to start because the loader could
  not find the library. These folders now get an rpath, as other libraries outside the
  default folders already did. See the [regression](tests/cli/install.rs).
- [x] **MEDIUM · GCC link-time optimization.** With `-flto`, GCC and `llvm-ar` installed,
  no static library could be linked, and the hint blamed the user's source. `llvm-ar`
  cannot index GCC's objects, so Easypp now uses the `gcc-ar` that matches the compiler.
  See the [regression](tests/cli/libraries.rs).
- [x] **HIGH · Header providers.** `<GLFW/glfw3.h>`, an example in the documentation, no
  longer linked GLFW after `fba9e46`. Comparing installed headers with the packages that
  own them on Arch Linux also exposed common libraries that were never found, including
  libjpeg, libtiff, GLU, GLEW, ICU, libevent and libsystemd. Easypp now reads more from a
  header's [path](crates/deps/src/system/header_names.rs): its folder, its file name and
  the folder behind a symbolic link. Headers that say nothing about their library are in
  a table of workarounds, and a [guide](docs/header-providers.md) lists what each library
  could change. ICU programs failed to link because only one of its three libraries was
  used. The same comparison on Ubuntu 24.04, and linking a real call from each of 145
  common headers there and on Arch, exposed more: MySQL, PCRE2, elfutils, Xaw, HDF5 for C++
  and X11's shared memory, input and test extensions. A package's own include folder
  now identifies its headers. Rarely included headers without a matching name still need
  `EASYPP_HEADER_PROVIDERS`, which used to reject every package whose headers are in
  `/usr/include`.
  `<stacktrace>` links GCC's separate library. See the [regressions](tests/cli/libraries.rs).
  One of them links a real call from each of 39 common headers when it is installed.
- [x] **HIGH · Generator dependency lookup.** At `065aecc`, Linux
  `easypp info` panicked with missing `grpc++` metadata and with a
  `GIO-2.0.pc` alias. Link flags alone could lead to indexing an absent
  CMake target. The [resolver](crates/deps/src/system.rs) checks the target
  first. Each [generator](crates/deps/src/codegen/generator.rs) selects
  its lookup rules. Three regressions failed before the fix and passed
  afterward. The same two projects now report the service schema that
  needs `grpc++` and select `GIO-2.0`, respectively. The Linux generator
  and packaging tests passed with gSOAP coverage limited by missing `wsdl2h`.
- [x] **LOW · Repeated work in generator queries.** At `a2d0cf1` even a
  yes-or-no tool check collected every requirement. The
  [queries](crates/deps/src/codegen/inputs.rs) now stop on the first match
  and preserve diagnostic order. [Linux checks](docs/architecture-review.md#generator-queries-after-a2d0cf1)
  compared allocations, missing-tool errors and CMake exports with the previous binary.
- [x] **LOW · Repeated generator package lookups.** At `8e3010e`, two
  gRPC services and two GLib generators returned six package entries
  for three libraries. [Component discovery](crates/deps/src/codegen/inputs.rs)
  now resolves each name and lookup rule once, in first-use order.
  The [regression](crates/deps/src/system.rs) failed before the change
  and passed afterward. A [mixed Qt and KD SOAP test](crates/deps/src/soap.rs)
  checks that the two generators can still require different lookups for
  `Qt6Core`.
- [x] **HIGH · Stale generated resources in native builds.** At `51e66f5`,
  redirecting a GLib asset directory to an older file left `easypp run`
  printing `old` instead of `new`. The [build plan](crates/build/src/builder/plan.rs)
  now checks the identities of inputs listed by generators in their dependency
  files. The [Linux regression](tests/cli/desktop.rs) failed before the fix,
  then printed `new` and skipped generation on the next unchanged build.
- [x] **MEDIUM · Older GLib resources in CMake exports.** In the same fixture,
  Ninja reported no work after the symlink changed. The [export helper](crates/packaging/src/export/resource_depfile.cmake)
  adds directories containing links to GLib's dependency file. The
  [regression](tests/cli/desktop.rs) caught both a direct and an indirect
  link change. On Linux, Ninja and Unix Makefiles picked up older assets
  through file links, chained links and paths with spaces. The next
  unchanged build skipped generation in all six cases.
- [x] **HIGH · Stale shader packs and Protobuf bindings in CMake exports.**
  At `66aff8f`, Ninja reused a shader pack after a nested include directory
  was redirected. A program also reported Protobuf field number 1 after
  the schema changed it to 2 through a directory link. The
  [shared helper](crates/packaging/src/export/depfile_paths.cmake) tracks
  the directories containing those links. The [shader](tests/cli/desktop.rs)
  and [schema](tests/cli/schema.rs) regressions failed before the fix and
  passed afterward, including a second build with no work.
- [x] **HIGH · Missing or duplicated QML resources.** At `ec1c253`, a
  commented-out entry in a Qt manifest excluded `Main.qml` from the
  automatic bundle. An explicit entry in CDATA could also appear in
  both bundles. [Qt discovery](crates/deps/src/qt.rs) now reads XML events
  for both resource selection and dependency tracking. The
  [Qt Quick regression](tests/cli/desktop.rs) failed before the fix and
  passed afterward on Linux in native and exported CMake builds.
- [x] **LOW · Unclear run errors.** `easypp run` for a Windows or macOS target handed the
  program to QEMU, which cannot run it, or asked for QEMU to be installed. When `exclude`
  left out every program, the error said that there were none. Both now
  [say](crates/core/src/cross.rs) what is wrong.
- [x] **HIGH · Archive ownership.** `easypp package`, merged in pull request 28,
  recorded the builder's account in `.tar.zst` files and its umask in every format.
  Extracting one as root could hand `/usr` to an ordinary user or close it to
  others. All formats now record root and mode 755 directories. See
  [packages](crates/packaging/src/bundle.rs) and its [test](tests/cli/package.rs).
- [x] **MEDIUM · CMake target names.** `easypp export-cmake` succeeded but CMake
  rejected the result when a test shared its program's name, or a target was called
  `test` or `install`. Clashing targets now get distinct names, and CTest and the
  installed files keep the originals. The [regression](tests/cli/install.rs) uses
  Ninja and shared libraries. Makefiles, Ninja Multi-Config, `DESTDIR` and an absolute
  binary directory were checked by hand with CMake 4.5.2.
- [x] **MEDIUM · Uppercase C++ extensions.** `.CC`, `.CXX` and `.C++` now build as C++
  too. GCC and CMake treat them as linker input or ignore them, so Easypp names the
  language explicitly. The [regression](tests/cli/build_selection.rs) covers Clang,
  GCC and CMake.
- [x] **MEDIUM · Package command scope.** The maintainer chose to ship `easypp package`
  as experimental. The help and [documentation](docs/build.md#packages-experimental)
  say so. Its `.deb` files still declare no dependencies.
- [x] **MEDIUM · Protocol Buffers examples.** The catalog at `ec77aa1` adds C++, C and
  gRPC projects, linked from the [guide](docs/build.md#protocol-buffers-and-grpc).
  They pass with Clang, GCC and CMake exports on Linux.
- [x] **HIGH · C with GCC 13.** Since `7245fd5`, every C source failed with the default GCC of
  Ubuntu 24.04 and of many clusters, which does not know `-std=c23`. Easypp now passes the
  older spelling of the same standard, `c2x`. The C examples pass there with GCC 13.3.
  See the [regression](tests/cli/build_selection.rs).
- [x] **MEDIUM · Rebuilding on another machine.** Since `b559aaa`, a build on a second
  cluster node compiled everything again, because each node has its own copy of the
  system headers with other inode numbers. Local inputs are now compared by time and size
  on another machine, and by file identity on the same one. The defect appeared when
  building one project alternately on two Aion nodes over GPFS. See the
  [regression](tests/cli/incremental.rs).
- [x] **LOW · Unchanged builds that compile again.** Building all 29 KDE Frameworks of
  tier 1 twice exposed two causes. A header reached through a generated folder counted as
  a new one, and moc wrote a source's output while still writing the file that source
  includes. The second build of every framework that compiles now does nothing.
- [x] **LOW · Wrong advice for undefined symbols.** When a program declared a function
  itself instead of including its library's header, the help said that the definition did
  not match. It now [names](crates/build/src/hints.rs) the library that is not linked, or
  a shared library that may not export the symbol.
- [x] **MEDIUM · Incremental builds.** [Random edits](tests/cli/random_edits.rs) now run in CI.
  After each one, the program must print the right number and a second build must do
  nothing. A longer comparison with clean builds covered compilers, profiles, linkage,
  interrupted builds and shadowed headers, and noticed a deliberately broken check.
- [x] **MEDIUM · Compile rules and moc.** Definitions from `[[compile]]` reached the compiler
  but not moc, so a signal inside an `#ifdef` was declared and never defined. Now moc and
  its output get the matching rules. CMake exports repeat the definitions
  that apply to a whole target, the only ones AUTOMOC reads. See the
  [regression](tests/cli/desktop.rs).
- [x] **LOW · Qt headers in KDE Frameworks.** Easypp did not find private headers without a
  module name, such as `<private/qaction_p.h>` and `<qpa/qplatformwindow.h>`, nor the
  `.moc` file of a source that has no class for moc. The 17 frameworks of tier 2 now
  build, one of them with extra `LDFLAGS`, and a second build does nothing. The tests of
  14 frameworks ran as `ctest` runs them. All passed except one that fails upstream too
  and one that needs a QML plugin layout the port does not have.
- [x] **LOW · Libraries without pkg-config files.** Easypp read CMake targets only for a
  list of KDE names. It now reads those of [every installed package](docs/build.md#libraries-that-only-ship-a-cmake-package),
  after all other lookups. The provider and flags of 6,338 KDE headers stayed the same,
  except for 27 that had no provider before. Ambiguous or unreadable targets are named in
  the error message. Running CMake for the few packages that need it is left for later.
- [x] **HIGH · Widgets in Qt Designer forms.** Easypp never read the headers a form names. A
  promoted widget did not compile, and `QSvgWidget` or `QOpenGLWidget` did not link.
  These headers now [count as includes](docs/desktop.md), read from the header that
  `uic` generates, and exported CMake projects find forms in other folders. The help
  for a missing header now says where the project has it.
  [Regression](tests/cli/desktop.rs).
- [x] **LOW · Other Qt inputs.** Easypp did not accept `#include "private/moc_a.cpp"`, stopped
  when a second header had the same name but nothing for moc, and took a plugin's
  `daemon.json` for the header of its D-Bus adaptor.
- [x] **MEDIUM · Valgrind headers.** A program that included `<valgrind/memcheck.h>` did not
  link, because `valgrind.pc` is for writing Valgrind tools. Easypp now
  [skips libraries with their own startup code](crates/deps/src/system.rs).
- [x] **LOW · Qt Test modules.** `<QtTestWidgets>` compiled but did not link QtWidgets.
- [x] **INFO · KDE Frameworks tiers 3 and 4.** All 22 frameworks build, including KIO and
  KTextEditor, and a second build does nothing. Of 243 upstream tests, 236 pass. The
  other 7 also fail with upstream's own build in the same headless session. The ports
  merge or move files where two libraries include each other's headers.
- [x] **HIGH · Libraries that share an include folder.** A program that included
  `<glib-object.h>`, `<gio/gio.h>` or `<gst/video/video.h>` did not link, because only
  GLib's or GStreamer's base package names the folder. Easypp now
  [picks the package whose library exports the names in the header](crates/deps/src/system/exports.rs).
  On an Arch machine this corrected 1,000 of 11,554 headers without a table of names, and
  none got worse. [Regression](tests/cli/libraries.rs).
- [x] **HIGH · A project's own `config.h`.** `#include <config.h>` read the file of an
  unrelated package, such as Valgrind's, without a message.
  [Regression](tests/cli/libraries.rs).
- [x] **MEDIUM · Context of generated sources.** Files from Flex, Bison and
  `easypp/generate.py` could not include the headers of their component by name, and
  `[[compile]]` rules did not reach them. [Regression](tests/cli/generators.rs).
- [x] **HIGH · GDBus services in debug builds.** With Clang, a service stopped in generated
  code on its first method call. [Regression](tests/cli/schema.rs).
- [x] **INFO · GNOME projects.** json-glib, GSound, libnotify, gnome-autoar, Template-GLib,
  Jsonrpc-GLib, Totem PL Parser, GNOME Font Viewer, Zenity and GNOME Logs build
  natively and as exported CMake projects, and a second build does nothing. Their 25
  ported tests pass. GLib enums and marshallers come from `easypp/generate.py`.
- [x] **MEDIUM · GSettings schemas.** A program with its own schema, such as GNOME Logs,
  stopped at startup because nothing compiled the schema. Easypp now compiles,
  installs and exports the schemas in `data/`. [Regression](tests/cli/desktop.rs).
- [x] **HIGH · Handlers in `.ui` files.** GtkBuilder could not find signal handlers or widget
  types defined in the program, so a common kind of GTK program, and GNOME System
  Monitor, built and then stopped at startup. [Regression](tests/cli/desktop.rs).
- [x] **MEDIUM · GLib callbacks in debug builds.** With Clang, libgweather and libsoup stopped
  where they call a callback cast to a type such as `GFunc`. [Regression](tests/cli/desktop.rs).
- [x] **MEDIUM · Relative paths in exported compile rules.** Flags such as `-Iinclude` worked
  natively, but the exported CMake project looked for the folder in its build
  directory. [Regression](tests/cli/editor_tools.rs).
- [x] **LOW · Hint for a missing `main()`.** When a project library held a file with its own
  `main()`, easypp suggested linking that library. It now says that the program
  needs a `main()`. [Regression](crates/build/src/hints.rs).
- [x] **INFO · More GNOME projects.** libsecret, libsoup, libgweather, gcr, GtkSourceView, File
  Roller, GNOME System Monitor and GNOME Text Editor build natively and as exported
  CMake projects. Their remaining test failures come from upstream code, the
  network, or tests that cannot run in parallel or with sanitizers.
- [x] **HIGH · MPI projects exported to CMake.** With the Open MPI module on Aion the
  exported project failed to link, because CMake removes the repeated `-Wl,-rpath` in
  its pkg-config file. pkgconf 3 removes it too, which also broke native builds.
  [Regression](tests/cli/package.rs).
- [x] **LOW · Programs outside `src/bin`.** With `main.c` in the project folder, easypp
  reported an empty list of programs. It now says where to move the file.
  [Regression](tests/cli/beginner.rs).
- [x] **INFO · EasyBuild and Spack recipes.** The experimental `easypp package` writes them
  with a source archive. An unedited recipe for the spectral example installed with
  EasyBuild 5.1.1 on Aion and ran on two MPI ranks. A small zlib project installed with
  Spack 1.3.0.dev0 on Arch Linux. No recipe with MPI has been tried with Spack.
- [x] **INFO · Comparison with other tools.** The [comparison](docs/comparison.md) counts lines,
  edits and messages for the same projects, and covers five existing HPC codes. The
  classroom pilot still has to show whether people find easypp easier.
- [x] **HIGH · Packages of switched-off code.** Portable codes include CUDA, HDF5 or FFTW
  behind macros. Easypp counted those includes even when the macro was off. Quicksilver
  did not build without `nvcc`, LAMMPS loaded unused modules, and exports and
  recipes required unused packages. The compiler now decides which includes count.
  Regressions for [modules](tests/cli/hpc.rs), [CUDA](tests/cli/cuda.rs) and
  [exports](tests/cli/package.rs).
- [x] **HIGH · Include folders in compile rules.** Discovery ignored `-I` in a `[[compile]]`
  rule. It then matched project headers with installed packages of the same name and
  did not link the project's own library. [Regression](tests/cli/libraries.rs).
- [x] **MEDIUM · Older glibc versions.** On RHEL 8 (glibc 2.28), `dlopen` and threads
  are in separate libraries, so LAMMPS failed to link. Their headers now add `-ldl`,
  `-lpthread` or `-lrt` there. [Regression](crates/deps/src/system.rs).
- [x] **INFO · C++ HPC codes.** LULESH, HPCG, Quicksilver, miniFE and LAMMPS (534 source files)
  build with MPI on Arch Linux and on Aion. On Arch Linux, LULESH, miniFE and
  Quicksilver give the same results as their own build systems, as do the `lj`, `eam`
  and `chain` benchmarks of LAMMPS. HPCG reports valid results. LAMMPS also installed on
  Aion from an unedited EasyBuild recipe, and its CMake export builds. Quicksilver needs
  `-include cstdint` with current compilers, in its own build as well. On Aion, all five
  also run with the Intel compilers and MPI of 2023 and 2025. LAMMPS used `-std=c++17` there,
  because the 2023 compiler rejects GCC 13's `<ranges>` in C++23. The Cray
  compilers were not tried.
- [x] **MEDIUM · CMake packages outside `/usr`.** easypp ignored `CMAKE_PREFIX_PATH`, which
  CMake reads and EasyBuild modules set. [Regression](tests/cli/libraries.rs).
- [x] **MEDIUM · Kokkos.** Its CMake targets use a definition for one language and
  `OpenMP::OpenMP_CXX`. easypp could not read them and suggested the wrong targets.
  Regressions for [definitions](crates/deps/src/cmake.rs) and [targets](crates/deps/src/system.rs).
- [x] **MEDIUM · CUDA from NVIDIA's HPC SDK.** Its `nvcc` starts another toolkit's, so easypp
  reported a missing `cuda_runtime.h`. It now asks `nvcc` for the real folder.
  [Regression](tests/cli/cuda.rs).
- [x] **INFO · Kokkos, HDF5 and CUDA codes.** miniMD with Kokkos 4.5 gives the same energies
  as its own build and from its CMake export on Arch Linux. h5bench on 8 ranks on Aion
  writes a file of the same size and layout as its own build. BabelStream runs on a V100
  on Iris.
- [x] **MEDIUM · Project headers matched to unrelated packages.** Arch installs `draco.pc`
  and 14 AWS SDK files with the relative folder `-Iinclude`. Easypp read it below the
  project, so a project with its own `include/util.hpp` used the header and linked
  draco. Relative folders in package files now count only below a relative search path.
  [Regression](tests/cli/libraries.rs).
- [x] **HIGH · Ctrl+C while a program runs.** Easypp ended at once instead of waiting.
  In `easypp debug`, Ctrl+C closed the session and left the debugged program running.
  With `easypp run`, a program that saves its work was cut off from the terminal, and a
  copy of the project's programs stayed in `.easypp-runtime` each time. Easypp now waits
  for the program, passes on a signal sent only to easypp, and removes leftovers of
  killed runs after a day. Checked in a real terminal, including LLDB.
  [Regression](tests/cli/writers.rs).
  Windows waits for the program too. [Native test](tests/native_host.rs), run under Wine.
- [x] **HIGH · Crashes reported as success on Windows.** A crash there has a negative exit
  code, which `easypp run` turned into 0 without a message. It now fails and names the
  program and code. `easypp test` was not affected. [Native test](tests/native_host.rs).
- [x] **HIGH · Older copies ignored on Windows.** Copying an older version over a source or
  header keeps the older time there, as Explorer and `copy` do. Easypp compared only times,
  reported success and ran the old program. It now also compares the creation time and
  size. [Native test](tests/native_host.rs).
- [x] **MEDIUM · Windows libraries.** A program with `<winsock2.h>`, `<wingdi.h>`,
  `<mmsystem.h>` or many other MinGW headers did not link, and nothing in `easypp.conf`
  could add the library. Easypp now selects the import library that exports the functions
  of the header, without a table. The rule was tried on all 1601 headers of WinLibs
  GCC 16.2. A program that includes only `<windows.h>` still needs the header of the
  library, and the error says so. [Unit tests](crates/deps/src/system/exports.rs),
  [native test](tests/native_host.rs).
- [x] **LOW · Help for Windows mistakes.** A program without `main()` was explained as a
  missing `WinMain`, sources that PowerShell saved as UTF-16 got a page of errors, and
  `easypp test` printed crashes as negative numbers.
- [ ] **INFO · Windows beginner sweep, Wine only.** About 55 small projects with typical
  mistakes, spaces and accents in folders, CRLF, BOM, read-only files, several builds at
  once and a rebuild while the program runs. Open, because Wine cannot tell: sources with
  accents in their *file* name fail there in GNU as, and an include in another case
  (`"Util/util.hpp"`) selects no library. Repeat both on real Windows. Paths of more than
  260 characters build, but the program cannot start and the message does not say why.
- [x] **LOW · Settings without effect.** `easypp.toml` and `easypp.conf.txt` were ignored
  silently, and `flags = ["-DA -DB"]` reached the compiler as one argument. Easypp now
  warns and shows the correction. [Regression](tests/cli/beginner.rs).
- [x] **INFO · Upgrading easypp.** Eleven examples and a mixed project built by `dc99ac7`
  (23 December) were built and tested with the current version on the same folders and
  caches, then built with the old version and the new one again. Each switch rebuilt
  everything once, and a later build found nothing to do. With header units, one source
  compiles a second time, as after any full rebuild there. The mixed project was also
  edited between versions, in Debug, Release and with shared libraries, and always ran
  the current code. The upgrade smoke test passed.
- [x] **INFO · Interrupted builds.** Ctrl+C, a closed terminal, `SIGTERM` and `SIGKILL` at
  different moments never damaged a build. If only easypp is killed, running compilers
  finish first and keep the project lock, so the next build waits for them.
- [x] **MEDIUM · Full disk or quota.** Commands ran in a private 64 MB filesystem with
  different amounts of free space. Every build recovered once space was free, also after
  source changes. When Clang ran out of space it asked for a bug report, and easypp only
  said to fix the errors. It now explains that the disk is full. The crashing Clang also
  downloaded debug files, which took 43 seconds on Arch; compiler and linker commands no
  longer do that. A failed `easypp new` left a folder that blocked the next attempt; it
  is now removed. [Regression](tests/cli/beginner.rs).
- [x] **LOW · Configuration and dependency mistakes.** About 50 mistakes with `easypp.conf`,
  dependencies, tests and copied or damaged build folders were tried. Easypp now warns
  about a `[[compile]]` path that does not exist, and explains `[compile]`, a missing
  list, `fmt = "11.0"`, a mistyped Git URL, `deps add fmt` and headers in `include/`.
  Tests that hang or crash, copied projects and stale build files needed no change.
  [Regression](tests/cli/beginner.rs).
- [x] **MEDIUM · Wrong help for misplaced files.** With `helper.cpp` next to `main.cpp` in
  `src/bin`, easypp said that the definition did not match, although it did. For
  `src/libs/score.cpp` it named a library `score.cpp`. It now says where the file belongs.
  [Regression](tests/cli/beginner.rs).
- [x] **LOW · Beginner mistakes without useful help.** About 65 deliberate mistakes were
  tried. Easypp now also explains `src/main.cpp`, folders such as `src/lib` and `tests`,
  `main.cpp.txt`, misspelled headers, C++ headers in `.c` files, and functions or
  `main()` defined twice. Similar names come from the headers that exist in the project
  and the compiler's include folders, not from a list. Commands and exit codes did not change. `conio.h`,
  `windows.h` and `graphics.h` still get the general advice to look for a package.
  [Regression](tests/cli/beginner.rs).
- [x] **MEDIUM · Kokkos for a GPU.** easypp did not know the CUDA targets of CMake, passed
  `-MP`, which `nvcc_wrapper` cannot handle, and passed its own `-std` as well as the
  project's. The help also listed only the targets that did not fit. Regressions for
  [targets and help](crates/deps/src/system.rs) and [flags](tests/cli/incremental.rs).
- [x] **INFO · Larger GPU codes.** On a V100 on Iris, Quicksilver gives the same particle counts
  as its own GPU build on one and two ranks. miniMD with Kokkos 4.5.1 and CUDA 12.6 gives the
  same energies as its own build on one rank, from `.cu` files and with `nvcc_wrapper`. On two
  ranks it fails inside UCX, as its own build does. Their CMake exports were not tried on a GPU.
- [ ] **LOW · `nvc++` as the host compiler.** NVHPC 24.11 has no C23 and no sanitizers,
  rejects `-std=c++2b` and `-ffast-math`, and does not let `-w` override `-Werror`.
  [Documented](docs/hpc.md#cuda) as unsupported. Decide whether Release builds of C++ are worth it.
- [x] **HIGH · Loaded MPI replaced by another.** Intel's 2025 MPI module sets no pkg-config
  path, so easypp loaded Open MPI over it and the programs crashed. When two MPI
  installations were loaded, it could also pick the one the compiler did not use.
  The `mpi.h` that the compiler finds now decides. [Regression](tests/cli/hpc.rs).
- [x] **HIGH · Intel compilers and Clang 16.** They reject `-std=c++23`, so no C++ project
  built. easypp now passes the same standard as `-std=c++2b`.
  [Regression](tests/cli/incremental.rs).
- [x] **MEDIUM · Module libraries with Clang.** Clang does not report the folders of
  `LIBRARY_PATH`, so easypp missed libraries there that have no pkg-config file.
  The MPI regression covers both compilers.
- [x] **MEDIUM · Cancellation during local array staging.** At `51daaae`, cancelling
  task 0 while it copied a 192 MiB executable left a temporary file in `bin/`.
  Task 2 failed launch verification and produced no program output. The same
  symptom occurred in CI run 51756033063, but the log there did not include
  enough information to establish the cause. Earlier runs, including
  1,000 cancellations on December 26, did not reproduce the failure.
  [Object staging](crates/hpc/src/objects.rs) now keeps partial copies in the
  private store. [Cleanup](crates/experiments/src/storage.rs) reclaims them
  under the exclusive history lock. On December 27, task 2 completed and
  `jobs clean` removed the partial copy in four consecutive Linux runs with
  cancellation during staging. The [CLI regression](tests/cli/experiments.rs)
  limits file size for the first worker so it dies during the executable copy,
  then verifies that a second worker launches from the same directory.
  The unit tests check file creation in the launch directory and cleanup
  while the history is busy or idle.
- [x] **MEDIUM · Interrupted publication left data behind after cleanup.**
  At `4322d98`, a worker could stop after creating the store's permanent
  hard link and before publishing the launch file. If cleanup saw the
  permanent name first, it skipped that file. On Linux, all 16 objects in
  a reproduction needed a second cleanup. [Storage cleanup](crates/experiments/src/storage.rs)
  now rechecks objects whose temporary links disappeared after the first
  visit. The [CLI regression](tests/cli/experiments.rs) checks the preview,
  first cleanup, preservation of a live launch and an empty second cleanup.
  On December 27, a 512-object fixture on both tmpfs and the checkout filesystem
  removed all 895 unused names in one run and kept all 128 referenced objects.
- [x] **MEDIUM · Latest log selection and Slurm restarts.** At `24d4c2f`,
  a symlink with a newer target hid a local array's readable output.
  Slurm lookup accepted names like `slurm-42-r01.out` and treated ordinary
  files as failed starts. [History](crates/experiments/src/history.rs) now
  ranks existing regular logs for both backends. [Slurm](crates/hpc/src/slurm/batch.rs)
  validates restart numbers for both logs and failure markers. Only
  directories count as markers. The [local array and submission tests](tests/cli/experiments.rs)
  and [Slurm log test](tests/cli/slurm.rs) reproduced the failures on Linux.
- [x] **HIGH · Wrong-cluster cancellation of Slurm arrays.** At `ff2d5c0`,
  when `sbatch` returned a bare ID, an allocation on Iris protected only its
  own task. Cancelling the array or a queued sibling still reached the mock
  `scancel` on Aion. [History](crates/experiments/src/history.rs) now checks
  the recorded allocations when the submission lacks a cluster name.
  The [regression](tests/cli/experiments.rs) covers previous attempts,
  conflicting sites, grouped records, stale files and independent preparation
  jobs. On December 27, a Linux fixture with 100,000 tasks and only the last
  allocation recorded blocked all 15 wrong-cluster requests. Median times
  for five queries each were 24–26 ms on tmpfs. No live scheduler was used.
- [x] **MEDIUM · Missing Slurm step accounting.** At `1695cff`, a mock
  `sacct` reported `92172K` before the parent row and `jobs --json` lost the
  reading. A later parent-only response also erased a saved reading offline.
  The [parser](crates/hpc/src/slurm/batch.rs) now resolves parents first.
  The [cache](crates/experiments/src/accounting.rs) retains omitted steps
  for the same cluster, restart count and final state. The Linux
  [regressions](tests/cli/experiments.rs) cover reordered rows, refreshed
  readings, partial responses, older task files and offline queries.
- [x] **LOW · Tampering test changed inputs too early.**
  `queued_tasks_use_frozen_inputs_and_detect_tampering` failed once locally: the job's
  supervisor was gone right after a task was seen running. A task is `RUNNING` while
  its inputs are still being verified, so the test could also invalidate the first
  task, and the job ended before it was cancelled. Reproduced with 4,000 input files.
  The test now waits until the program starts. easypp behaved correctly.

## Development checks completed

- [x] **CI reliability.** The [catalog harness](tests/cli/examples.rs) checks
  optional prerequisites before execution. Compiler and test errors containing
  dependency-like messages fail the suite. Linux missing-tool checks ran locally.
- [x] **macOS and Windows lints.** `PackageFormat::is_recipe` is only used on Linux, so
  Clippy rejected it as unused elsewhere. The native jobs stopped there from December 25
  and ran no tests (run 51921498246). It is now Linux-only. Clippy passes for
  `aarch64-apple-darwin` and `x86_64-pc-windows-gnu`, checked from Linux. The eight
  native tests and eight folder installation tests of the Windows GNU build pass under
  Wine 11.23 with GCC 16.2, and a compiler behind a junction causes no extra rebuilds.
  Real Windows, the MSVC build and macOS still have to pass in CI.
- [x] **Incremental builds.** Compared clean, edited and repeated builds with
  GCC and Clang. Covered compiler wrappers, response files, header shadowing,
  SDK directory replacement, indirect and dangling links, and library searches
  in driver arguments. See [regressions](tests/cli/incremental.rs) and `b559aaa`.
- [x] **Visibility and shared flags.** Tested static and shared installations
  through native and CMake builds with independent CMake and pkg-config clients.
  Keep discovery generic. The [consumer matrix](paper/eval/visibility/README.md)
  and [Vinnie Falco follow-up](docs/review-follow-up.md#where-inference-stops)
  document ABI conflicts, private flags and limits of automatic inference.
- [x] **Installation and recovery.** Checked interrupted updates, concurrent
  writers, local edits, relocation and uninstall. The [hosted baseline](docs/1.0-plan.md#3-check-the-boundaries-of-support)
  also covered signed dylibs and recovery after a failed DLL update.
- [x] **Automation and first use.** Checked [frozen reports](tests/cli/reports.rs),
  grading outcomes, help, prefixes and completions. Generated all five completion
  scripts. Interactive checks covered Bash and Zsh.
- [x] **Native diagnostics.** `d52d77a` fixed false readiness when C flags were
  invalid or the compiler produced no output. `5b4944d` added compiler reporting
  to CI. On Linux, 523 release tests passed across the workspace, documentation
  and ReFrame runs. Formatting, Clippy, the beginner walkthrough and installed
  student, staging, grading, fresh-cache Conan and documentation checks passed.
  Linux also type-checked the Windows Rust target with LLVM tools and MinGW
  headers. This check did not run Windows binaries.
- [x] **Changes merged from `main`.** Reviewed `f430458` through `277e2c5` after
  the rebase. Compared `gix` with the Git CLI for tags, pins, file modes,
  line endings, encodings, filters, submodule folders and protocol limits.
  Only the transport differences above needed a fix. With it, 524 release tests,
  formatting, Clippy, the beginner walkthrough, native tests on stable Rust,
  installed student and Conan checks and both visibility backends passed on Linux.
  The x86-64 and ARM64 musl binaries built in the `cross` 0.2.5 images. The
  [release workflow](.github/workflows/release.yml) has not run since the change.
- [x] **HIGH · Release published before its archives.** The workflow created a public
  release before building anything, so one failed build would leave downloads missing,
  and no archive could be checked first. It also ran only for a version tag, so its
  current form was never tried. Releases now start as drafts, and pull requests that
  change the workflow build all four archives without uploading them. The
  [Linux builds](docs/1.0-plan.md#release-build-rehearsal-on-december-24-2026) passed
  locally, and the [hosted run](https://github.com/tcanabrava/easypp/actions/runs/51533239139)
  built all four archives, including macOS and Windows.

## Qualify the Linux x86-64 candidate

The [latest rehearsal](docs/1.0-plan.md#release-build-rehearsal-on-december-24-2026)
passed on Arch Linux and Ubuntu 24.04 with a development archive from `af6428b`.
Use the [current release procedure](docs/releasing.md) and record the exact
artifact in the [candidate record](docs/1.0-plan.md#candidate-record).

- [ ] **Version and inputs.** Align workspace and internal dependency versions,
  lockfile, release examples, docs and [EasyBuild recipe](packaging/easybuild/).
  Verify the catalog commit is available, and compare locked Cargo metadata with
  `easypp --version`.
- [ ] **Build and CI.** Record the candidate commit, CI jobs, x86-64 musl
  binary and archive SHA-256 values. Rerun the visibility matrix on both backends.
- [ ] **Archive and upgrade.** Use the same archive on Arch Linux and Ubuntu
  24.04 with Clang. Run [student, staging and grading](.github/scripts/installed-smoke.sh)
  on both, plus fresh-cache Conan and documentation on Arch. Run the
  [upgrade check](.github/scripts/upgrade-smoke.sh) against an identified baseline
  on both. Label a development baseline explicitly.
- [ ] **Classroom pilot.** Follow the [30-minute handout](docs/classroom-pilot.md)
  with a student and instructor using the archive. Record time to first passing
  test, interventions, confusing diagnostics, the result `42` and all four
  grading outcomes from a separate checkout.
- [ ] **Release decision.** Hold for a reproducible wrong build, data loss,
  a broken stable workflow, a hidden required failure or an unverified archive.
  After maintainer approval, the [tag workflow](.github/workflows/release.yml)
  builds and publishes the assets. Verify public downloads and checksums, and
  repeat artifact checks if the bytes differ.

## Outside the 1.0 release scope

- Keep macOS and Windows experimental. Repeat discovery, build and Slurm launch
  on Iris and Aion before claiming stable HPC support.
- Revisit unrelated global flags after the CLI freeze. Defer
  installers and new platform support.
