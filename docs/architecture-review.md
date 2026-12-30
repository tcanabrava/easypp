# Architecture and line-count review plan

Baseline on 26 December 2026 at `189fe39` on `review/1.0-interrupts`.
See the [release review tracker](../REVIEW-PLAN.md), [code map](../CODEMAP.md)
and [compatibility contract](compatibility.md). Keep the 1.0 freeze in place.
The [original checklist](#work-in-priority-order) is complete. Resume at
[phase two](#phase-two-structural-simplification).

## Phase two. Structural simplification

**Resume here — 10, dead code and duplication.** Check the unused
[`built_in_boards` wrapper](../crates/platforms/src/firmware.rs) against
board selection, shell completions and platform variants. Then compare
the two places where [option selection](../crates/core/src/options.rs)
copies macros into `Known`. Check repeated option changes in watch mode
and cross builds before sharing any logic. Reconcile the final counts,
remaining checks and deferred work with the phase two baseline.

The baseline at `13dafe2` has 40,175 production Rust lines, 5,999 embedded test
lines and 52,769 physical lines under `src/` and `crates/`. Exclude the
top-level `tests/` directory. Preserve HPC, package generation and platform
support. During the 1.0 freeze keep changes local and compatible. Record
larger interface changes for separate review.

Work in order and keep one item active. When asked to continue, read the
resume point first. Record unrelated findings against their own item.
Change focus only for a blocking defect or a change in maintainer direction.

| Order | Priority | Area | What to establish before closing |
| --- | --- | --- | --- |
| 1 | HIGH | [Project discovery](../crates/build/src/project.rs) | Separate inventory, dependency resolution, visibility and flag preparation. Complete 1a–1c below. |
| 2 | HIGH | [Build execution](../crates/build/src/builder.rs) | Trace planning, scheduling, linking and artifact cleanup. Compare expected outputs with the actual plan for selective and incremental builds. |
| 3 | HIGH | [System dependencies](../crates/deps/src/system.rs) | Trace provider selection, probing, caching and flag generation. Verify consistent results for pinned, ambiguous and missing providers. |
| 4 | HIGH | [CMake export](../crates/packaging/src/export.rs) | Compare native and exported targets, generated inputs, compile rules and link visibility. Document intentional backend differences. |
| 5 | HIGH | [CLI orchestration](../src/main.rs) | Trace command selection, environment loading, locks and dispatch. Check that inspection commands avoid build side effects. |
| 6 | MEDIUM | [Cache infrastructure](../crates/build/src/cache.rs) | Map the inputs to each fingerprint and invalidation decision. Compare incremental and clean results after edits and redirects. |
| 7 | MEDIUM | [Installation](../crates/packaging/src/install.rs) | Trace staging, ownership, publication and rollback. Verify failure recovery, upgrades and uninstall. |
| 8 | MEDIUM | [HPC](../crates/hpc/src) and [experiments](../crates/experiments/src) | Compare environment, dependency and process handling. Preserve module replay, Slurm and provenance. |
| 9 | MEDIUM | [Crate boundaries](../CODEMAP.md#crate-dependencies) | Trace public APIs to callers. Identify misplaced decisions, redundant exports and avoidable dependencies. |
| 10 | LOW | Dead code and duplication | Verify suspected duplicates against platform and feature variants before removal. Reconcile final counts and deferred work with this baseline. |

### 1. Project discovery

- [x] **1a. Inventory.** Separate target enumeration from building the
  inventory. Check selection order, filters, duplicate names, exclusions,
  grammar inputs and declared generator outputs in previews and builds.
- [x] **1b. Dependencies and visibility.** Trace library and executable
  resolution in `discover`. Review repeated graph walks in `link_order`
  and `static_link_only`. Preserve private edges, stable link order, cycle
  diagnostics and test runners that supply `main`.
- [x] **1c. Build preparation.** Review how resolved dependencies become
  compile, ABI and link flags. Verify static and shared consumers, generated
  headers and platform-only builds. Record which decisions belong to the
  later build execution and system dependency reviews.

For each item, identify the callers and the decision they share. Remove
redundant work when supported by evidence, or explain why separate paths
are necessary. A file split alone does not close an item. Record the
commit, before and after measurements, regression coverage, checks run
and limitations. Update the resume point with the next concrete action.
Keep the [Linux verification history](#local-verification-on-linux) below.

### Phase two results

**1a · MEDIUM · Target previews** (`d766378`). [Discovery](../crates/build/src/project.rs)
used to retain full targets and a temporary inventory for `test --list`
and named debug selection. Both now keep names after the same validation
used by builds. Only the build constructs targets and retains the files.
Previews still enumerate the files in each selected component. The
[new test](../tests/cli/build_selection.rs) passed before and after the
change. It checks grammar-only entries and exclusions that prevent a
duplicate name.

On Linux, `src/tests/case0000` through `case2999` were directory symlinks
to one fixture with `main.cpp` and 20 headers. Both release binaries printed
the same 3,000 names in order. Across five measured `easypp test --list`
runs per binary after warm-up, median peak resident memory from `wait4`
fell from 21,564 KiB to 10,440 KiB. This measures a large listing only.
Production Rust grew by four lines to 40,179. Embedded tests stayed at
5,999 and physical lines in scope grew by seven to 52,776.

Formatting, release Clippy with warnings denied, all 223 workspace unit
tests, 133 selected release CLI tests, the beginner walkthrough, seven
stable native host tests and installed student and Conan checks passed.
The CLI selection included all 14 build selection, 11 HPC and six package
tests. The complete integration suite and native Windows and macOS checks
were not run.

**1b · MEDIUM · Repeated dependency walks** (`3dfbc08`).
[`link_order`](../crates/build/src/project.rs) now walks the build order once
per resolved target or library. Previously it walked twice, with a third
pass for static libraries with direct private dependencies. A public path
wins when two paths reach the same library. A direct private dependency
remains available to compile its owner. The static package uses the hidden
dependencies from that walk. Macro probes still need an earlier pass because
the final dependencies are unknown. Cycle checks remain in `topo_order`.

The [mixed visibility test](../tests/cli/install.rs) passed before and after.
It checks static and shared link order, runs both clients and verifies the
installed static pkg-config metadata. A one-off comparison extracted both
versions of `link_order` and enumerated all 59,049 graphs for four libraries
and one consumer in a fixed build order. Each possible edge was absent,
public or private. Full, compile, probe and hidden lists matched in order.
For the static consumer the walks inspected 231,220 build order positions
across these graphs, down from 661,932. This counts iterations only.
Production Rust grew by 45 lines to 40,224 for explicit visibility states
and results. Embedded tests stayed at 5,999 and physical lines in scope
grew by 49 to 52,825.

On Linux, formatting, release Clippy with warnings denied, all 223 workspace
unit tests and 207 selected release CLI tests passed, including 11 HPC and
six package tests. Both [visibility matrices](../paper/eval/visibility/README.md)
passed with 30 successful builds and 12 expected rejections per backend.
The beginner walkthrough, seven stable native host tests and installed
student and Conan checks passed. The full integration suite and native
Windows and macOS checks were not run.

**1c · MEDIUM · Build preparation** (`0b80cd1`).
[`Discovery::prepare_flags`](../crates/build/src/project.rs) and the
[builder's SDK check](../crates/build/src/builder.rs) now use the same
system dependency selection. Shared links use compile-visible dependencies.
Static executables also link private dependencies. Static QML libraries use
Qt module names for metatype discovery without storing linker flags.
Linux GTK executables still export symbols for GtkBuilder callbacks.
Keep command assembly and output validation in item 2 and provider flag
generation in item 3.

The [ABI checks](../crates/build/src/project/abi.rs) skip the per-source
walk when no compile rules exist. Driver and environment checks still run.
In a one-off project with a private SDK, 64 C++ library sources and one
client, this removes 65 empty rule lookups per discovery. Both release
binaries produced identical compile commands and matching library and
program report entries for each linkage. All four clients ran. In a separate
fixture both binaries rejected a conflicting host ABI rule and built the
selected ARM firmware. The expanded [SDK switch test](../tests/cli/reports.rs)
passed before and after the change. It checks private definitions, ABI
propagation and replacement of link flags without cleaning.

Production Rust grew by 12 lines to 40,236. Embedded tests stayed at 5,999
and physical lines in scope grew by 17 to 52,842. On Linux, formatting,
release Clippy with warnings denied, all 223 workspace unit tests and 268
selected release CLI tests passed, including desktop, generated headers,
platforms, HPC and packaging. Both visibility matrices passed all 84 cases
combined, including 24 expected rejections. The beginner walkthrough,
seven stable native host tests and installed student and Conan checks
passed. The full integration suite and native Windows and macOS checks
were not run.

**2 · HIGH · Incremental header checks** (`552614f`, item 2 remains open).
In a mixed C++ and Fortran project, a repeat build recompiled one source,
updated an archive and relinked six programs. The 113.78 seconds reported by
[`build_targets`](../crates/build/src/builder.rs) started after discovery.
The rebuilt object and link timestamps accounted for about seven seconds.

Two issues were reproducible. [Header shadowing checks](../crates/build/src/cache.rs)
repeated the same path walks for duplicate include directories and shared
headers. They now reuse the newest timestamp along each path within the
planning pass and compare it with each object's compile start. Separately,
a header included `../config.hpp` and tested for an unrelated header with
`__has_include`. A project root directory change triggered a rebuild.
The [regression](../tests/cli/incremental.rs) failed before the fix and
now checks both an unrelated file and real optional header changes.

A one-off Linux replay of 41 depfiles with 45,672 inputs took 129.24 seconds
before and 2.93 seconds after for the shadowing check alone. Filesystem
observations fell from 687,777 to 24,251. All decisions agreed. Three
repeat builds with the final binary took 6.14, 5.99 and 5.64 seconds wall
time with no compilation or linking. Cluster timings remain unverified.

Formatting, release Clippy and all 226 workspace unit tests passed. Before
the final dangling-root adjustment, 270 selected CLI tests, both visibility
matrices and installed student and Conan checks passed. The final checks
included 126 affected CLI tests, the beginner walkthrough, seven stable
native host tests and 62,208 path and timestamp comparisons. The full
integration suite and native Windows and macOS checks were not run.
Production Rust grew by 47 lines to 40,283. Embedded tests grew by 43 to
6,042 and physical lines in scope grew by 103 to 52,945.

**2 · MEDIUM · Selective cleanup** (`6a340a7`, closes item 2).
[`BuildPlan::new`](../crates/build/src/builder/plan.rs) describes the
discovered components. [`build_targets`](../crates/build/src/builder.rs)
can schedule fewer libraries. In a two-program check, a named static run
left the other program's edited library for its next run. Shared builds
updated the library immediately for runtime loading. Both preserved the
other executable and removed obsolete library artifacts when a library
became header-only. Cleanup therefore protects outputs from the plan,
including valid archives skipped by the scheduler.

With a name filter, cleanup skipped all program and test directories.
After deleting one C source and one generator input, the executable linked
correctly but six files remained under `obj/` with either linkage. The
[regression](../tests/cli/build_selection.rs) failed on the first stale
object. Cleanup now uses discovered targets for filtered builds and the
selected directories for whole categories. Built-in generators use target
names while project generators mirror source entries. The test checks both
linkages, dependency files, stamps, preserved executables, editor entries
and a repeat run with no compilation or linking. Separate Linux checks
confirmed that removing a Flex grammar or the generator script cleaned
up their outputs, including those for single-file programs and tests.
Unselected executables and objects kept their timestamps. Cleanup left
files outside the build tree intact when output directories were symlinks.

Production Rust grew from 44,021 to 44,025 lines. Embedded tests stayed at
6,570 and physical lines under `src/` and `crates/` grew from 57,814 to
57,821. The regression lives under `tests/`. Formatting, release Clippy,
the beginner walkthrough, seven stable native host tests and installed
student and Conan smoke tests passed on Linux. The release workspace suite
with ignored tests enabled reported 743 passes and zero failures (246 unit,
490 CLI and seven native host tests). Optional checks lacked MrDocs, Breathe,
the MSVC example or Windows SDK, ReFrame, SOAP tools, MXE, Spack or vcpkg.
The Boost.Multi beam profile and INQ hydrogen examples passed separately
on CPU. Cluster, GPU and native Windows and macOS runs remain unverified
for this change.

**3 · HIGH · System dependencies** (`d183eee`, closes item 3).
In a two-provider Linux fixture, `info --explain`, the header, library
search order and runtime result agreed. The automatic choice was version 2
and an exact pin selected version 1. Removing the pinned package's `.pc`
file already failed consistently with and without caching.

Removing a dependency listed in `Requires` exposed a different failure.
The [HPC probe](../crates/hpc/src/discovery.rs) rejected the package while
builds fell back to the incomplete flags and could run an old executable.
[`check_header_provider`](../crates/deps/src/system.rs) now validates the
expanded flags for both paths. Explicit pins report the package, header,
pin origin and query error. Automatic selection keeps its existing fallback.

Separately, a package that used `-isystem` could compile but discovery
overlooked its header. [Package discovery](../crates/deps/src/system/discovery.rs),
pin validation and header ownership checks now use the compiler argument
parser. Library searches reuse the linker argument parser. The discovery
fingerprint invalidates answers from the previous rules.

Both [regressions](../tests/cli/doctor.rs) failed before the changes.
They cover a missing package, a missing requirement, recovery, relative
paths and inferred and pinned system includes. All 16 combinations of
joined and split `-I` and `-isystem` paths, automatic and pinned selection,
and presence or absence of `pkg-config` passed a separate compile, link and
run check. An environment pin overrode a broken option pin as expected.
Production Rust grew from 44,025 to 44,034 lines. Embedded tests stayed at
6,570 and physical lines in scope grew from 57,821 to 57,829.

On Linux, the full release workspace run including ignored tests reported
745 passes and zero failures (246 unit, 492 CLI and seven native host tests).
Formatting, release Clippy, the beginner walkthrough, stable native host
tests, installed student and Conan checks and both additional HPC examples
on CPU passed. The optional tool and platform gaps listed for item 2 still
apply. Cluster and GPU validation remain pending.

**4 · HIGH · Generated C implementations** (`da5c56a`, closes item 4).
A [library fixture](../tests/cli/generators.rs) embedded a 5,000-character
string in a generated C file. The native build accepted it. The CMake
build failed on the compiler's 4,095-character portability warning.
[`component_sources`](../crates/packaging/src/export.rs) now applies the
same [generated C flags](../crates/build/src/builder/compile.rs) before
the user's source options. Both builds applied a scoped definition only to
the generated source. [Compile rule diagnostics](../crates/build/src/project.rs)
now recognize the path of a generated source under its component.

Previously any project generator made every dependency of its library
public. When a hook writes only implementation sources, discovery can use
the same include origins as for handwritten code. A second fixture with a
generated public header retained the conservative interface. In the first
fixture both static consumers linked the helper archive. Both shared
consumers linked only the public library, which linked the helper itself.
Independent consumers of both CMake installations ran successfully.

Changing the generator input changed the result from 42 to 52 under both
linkages in both backends. Ninja reported no work on the next build.
The native build used `-O2` and the CMake Release configuration used
`-O3` on this host. CMake controls its own optimization level and writes
its generated files in its own build directory.

The regression failed before the fix and passed afterward. Re-enabling
the long-string warning in the source rule made both builds reject the
same input. On Linux the release workspace run including ignored tests
reported 746 passes and zero failures (246 unit, 493 CLI and seven native
host tests). Formatting, release Clippy, the beginner walkthrough, stable
native host tests, installed student and Conan checks and the Boost.Multi
and INQ CPU examples passed. The optional tool and platform gaps listed
for item 2 still apply. Production Rust grew from 44,034 to 44,048 lines.
Embedded tests stayed at 6,570 and physical lines in scope grew from
57,829 to 57,847.

**5 · HIGH · CLI orchestration** (`e2667b8`, closes item 5).
During an interrupted source dependency update, `info` and `options NAME`
could restore old copies and remove the journal. Both now use the same
[inspection mode](../crates/provision/src/dependency/sources.rs) as
[`info --check`](../src/doctor.rs). The
[recovery test](../tests/cli/dependency_managers.rs) failed on plain
`info` before the fix. It now checks the journal bytes and partially
published copies after each inspection, then verifies that a frozen build
can still recover offline.

[`run`](../src/main.rs) resolves the project root once per process image
and shares the result with [environment loading](../src/invocation_env.rs),
dispatch and diagnostics. Without re-execution the diagnostic path used to
walk the ancestors three times. Loading a nonempty `.env` still restarts
EasyPP, so each side of that restart looks up the root once. Standalone
toolchain checks still work outside a project.

Linux traces from `src/tests/generated` used a root `.env` selecting
`lab`, a generator and an uninstalled Conan requirement with a stub
Conan version probe. All six commands selected `lab`. None installed a
package, ran a generator job or wrote build outputs.

| Commands | Project lock | Observed behavior |
| --- | --- | --- |
| `info`, `options NAME` | Yes | Both need the resolved graph and diagnosed missing metadata. With dependencies available they can populate the discovery cache. |
| `info --check`, `info --explain` | No | Probed tools and warned about missing metadata. Neither ran the hook. |
| `options` | Yes | Read settings without resolving the full graph. Only the separate save form changes saved values. |
| `test --list` | No | Asked for the plan once and listed both generated and handwritten tests. |

Overriding `lab` with `local` via an explicit environment file and
`--no-cache` left no build directory. Selecting `local` on the command
line with caching enabled created only the discovery database and its
lock and WAL files. Production Rust grew from 44,048 to 44,054 lines.
Embedded tests stayed at 6,570 and physical lines in scope grew from
57,847 to 57,853.

A separate check with and without caching confirmed that all four graph
inspections reported a pending update. A subsequent build recovered it.
On Linux the release workspace run including ignored tests reported 746
passes and zero failures (246 unit, 493 CLI and seven native host tests).
Formatting, release Clippy, the beginner walkthrough, stable native host
tests, installed student and Conan smoke checks and the Boost.Multi and
INQ CPU examples passed. The optional tool and platform gaps listed for
item 2 still apply. Cluster and GPU runs remain pending.

**6 · HIGH · Stale include scans** (`db972d7`, closes item 6).
Replacing a read-only hard-linked header with a different file of the same
size and timestamp made a warm build link the wrong library. The compiler
needed `two` but discovery still selected `one`. The linker failed.
Bypassing the cache or cleaning the build selected `two` and printed 42.
Both literal and macro-expanded includes reproduced the failure.

[`input_time`](../crates/core/src/process.rs) deliberately ignores Unix
change time for these files because adding links to a shared snapshot
changes it. The [include index](../crates/build/src/cache.rs) and
[compiler probes](../crates/build/src/project/include_probe.rs) now use
the same file stamp as [module scans](../crates/build/src/modules/cache.rs).
It includes device and inode on Unix, with the existing GPFS device
normalization. A scan still checks preprocessing conditions. Compiler
probes also check resolved paths, command arguments, toolchain, environment
and search paths.

The source table now stores a path and one checksummed scan containing
its stamp. Opening schema 26 with the new binary refreshes discovery
records once. The upgrade test verifies that the CUDA setting survives.
A separate upgrade from `e2667b8` preserved `default` for `local` and
`sm_90` for `lab`, including when queried with `--no-cache`.

The [regression](../tests/cli/incremental.rs) failed before the fix and
passed afterward. Independent Linux fixtures exercised a same-length edit
with restored modification time, a parent symlink redirect to an older
tree and a hard-link replacement. Each used literal and macro includes
with warm, `--no-cache` and clean builds. Those 18 runs and two upgrades
from the previous binary selected `two`, compiled the program and the
new library, printed 42 and compiled nothing on the next run.

[`Cache::system`](../crates/build/src/cache.rs) separately validates the
[system fingerprint](../crates/deps/src/system/discovery.rs) before reusing
header and package answers. It covers compiler and tool identities, flags,
search directories and package metadata. Redirecting a parent directory
of `PKG_CONFIG_LIBDIR` refreshed the snapshot. Warm, `--no-cache` and
clean builds all picked up the changed definition and printed 42.

The first full run caught an extra module scan on an unchanged build.
[Module inputs](../crates/build/src/modules.rs) include parent directories.
The regular-file check now stays in the macro probe. The
[module regression](../tests/cli/modules.rs) passed on the corrected code
in debug and release builds.

Production Rust fell from 44,054 to 44,048 lines. Embedded tests grew from
6,570 to 6,573 and physical lines in scope grew from 57,853 to 57,854.
On a synthetic project with 1,000 headers, the database and write-ahead
log together grew from 1,046,488 to 1,174,208 bytes after initial
discovery. Median warm `info --release --verbose` time was 27.71 ms
before and 28.35 ms after over 30 alternating runs per binary. The
timings overlapped and other tests were running on the same host.

The final Linux release workspace run including ignored tests reported
747 passes and zero failures (246 unit, 494 CLI and seven native host
tests). Formatting, release Clippy, the beginner walkthrough, stable native
host tests, both installed smoke checks and the Boost.Multi and INQ CPU
examples passed. The optional tool and platform gaps listed for item 2
still apply. Cluster and GPU execution remain unverified.

**7 · HIGH · Shared installation cache** (`40a0b34`, closes item 7).
Upgrading a project that dropped its last GSettings schema removed the
XML file but left the schema visible in the prefix's shared cache. With
a stray `gschemas.compiled` in the source tree, the installer also copied
it over the shared cache, claimed ownership and included it in staged
packages. The [regression](../tests/cli/desktop.rs) failed before the
fix and now checks that another application's schema survives.

[Installation](../crates/packaging/src/install.rs) always excludes the
shared cache from project files. Both backends now use the paths changed
by the operation to decide whether to refresh it. This replaces the
new project's schema flag at install time and two directory listings at
uninstall time. [Folder installs](../crates/packaging/src/install/folder.rs)
refresh after publication. On Linux the [transaction](../crates/packaging/src/install/transaction.rs)
keeps the prefix locked during refresh. Only committed changes with a
managed ownership manifest qualify. Staged packages leave compilation to
the target system.

In two temporary Linux prefixes, `SIGKILL` interrupted an upgrade after
header replacement and again in a separate run after removal of an
obsolete header. Recovery restored the original headers and the exact
manifest bytes. Retrying with `--override` published the new set. Uninstall
left only a locally edited header and an unrelated header. A third
interruption during GLib refresh left a committed transaction. The next
invocation refreshed the cache and kept the committed manifest.
An override-only project changed a separate program's GSettings default
from 42 to 12 on install, then to 13 on upgrade. Uninstall restored 42.

ZIP, tar.zst and Debian archives with and without a schema all contained
the expected headers and XML files. None included the cache, manifest
or journal. Production Rust grew from 44,048 to 44,065 lines. Embedded
tests stayed at 6,573 and physical lines in scope grew from 57,854 to
57,874.

On Linux the full release workspace run including ignored tests reported
748 passes and zero failures (246 unit, 495 CLI and seven native host
tests). Formatting, release Clippy, the beginner walkthrough, stable
native host tests, installed student and Conan checks and the Boost.Multi
and INQ CPU examples passed. The optional tool and platform gaps listed
for item 2 still apply. Cluster and GPU execution remain unverified.

**8 · HIGH · Module replay after preparation** (`fa5eec2`, closes item 8).
With `base/1` and `math/2` in the `lab` environment, a local job built and
ran with revision 2 of the math modulefile. A simulated Slurm job kept the
submitted project configuration after a checkout edit. Updating the site
file while queued selected revision 3 at build time. The compiler flag,
`PKG_CONFIG_PATH`, loaded names and SHA-256 hashes in `jobs --json` matched.
Changing the file again before launch produced a revision 3 executable
running with revision 4 under the same module name.

The [workspace key](../crates/experiments/src/snapshot.rs) describes the
incoming environment. The build can then load more modules. The
[report](../crates/build/src/report.rs) and [launch plan](../crates/hpc/src/slurm.rs)
now share the [module names and file hashes](../crates/core/src/toolchain/cluster.rs)
from that build. Each worker checks the recorded paths after replay,
including on reuse of an existing plan. This keeps module discovery out of
submission and avoids scanning EasyBuild recipe directories on each rank.
It adds a read of each tracked modulefile per launching process. Measure
that cost on shared storage when the clusters return.

The [Slurm regression](../tests/cli/slurm.rs) launched all four simulated
ranks before the fix. It now rejects both a changed file during replay
and a preloaded stack missing the recorded file. The [Lmod fixture](../tests/cli/hpc.rs)
also checks that a partial group load cannot leak an exported variable
into the retry. In a separate local array with two tasks and the same
build key, task 0 changed the modulefile and task 1 stopped before running
the program. Files unreadable at build time and changes to external
libraries behind unchanged modulefiles remain outside the check.

Production Rust grew from 44,065 to 44,093 lines, embedded tests from
6,573 to 6,574 and physical lines under `src/` and `crates/` from 57,874
to 57,908.

On Linux the full release workspace run including ignored tests reported
748 passes and zero failures (246 unit, 495 CLI and seven native host
tests). Formatting, release Clippy, the beginner walkthrough, stable
native host tests, installed student, grading, staging and Conan checks
and the Boost.Multi and INQ CPU examples passed. Optional checks lacked
MrDocs, Breathe, ReFrame, SOAP tools, MXE, Spack, vcpkg, a Windows SDK
or the MSVC catalog example. No hosted CI, native macOS or Windows,
Iris, Aion or cluster GPU validation was performed for this change.

**9 · MEDIUM · Source preparation and package selection** (after `fa5eec2`,
closes item 9). During an interrupted source update, `info --check` parsed
a partially replaced library manifest and reported a TOML error before
checking the recovery journal. The [regression](../tests/cli/dependency_managers.rs)
failed on that diagnostic. It now checks `info`, `--check`, `--explain`
and `options NAME` and verifies that the partial copy and journal stay intact.

[Provisioning](../crates/provision/src/dependency.rs) now resolves the source
graph once for dependency options and package selection. Builds, toolchain
checks and the watcher use the same order. Package selection still follows
module replay. Experiment submission prepares only the sources it needs to
freeze. A fresh local dependency supplied its requested macro, inherited
Conan by default and disabled that requirement in the lab profile. After
an edit, the lab build wrote the expected vcpkg manifest before invoking
a deliberately failing installer stub.

On a Linux project with one library and one local source dependency,
`strace` counted successful opens of `easypp.conf` across the project and
dependency trees. A repeat release build went from 16 to 10, `info --check
--release` from 17 to 11, `options` from 11 to 8, `options ssl` from 26 to 20
and `cuda-arch` from 15 to 12. All five preserved output and exit status,
including the expected diagnostic for a project without CUDA sources.

Cargo metadata matched the [crate diagram](../CODEMAP.md#crate-dependencies).
The CLI uses all three [provisioning re-exports](../crates/deps/src/lib.rs)
for Conan checks, dependency handling and catalog downloads. Keeping this
documented interface avoids adding direct dependencies to four crates.
The lower-level option merger is now internal to core and the one caller
of the metadata directory accessor reads the list directly. Cargo Machete
flagged only `branches`. The Miri dependency graph confirmed that the
direct dependency enables its `std` feature for Turso. Keep it.

Production Rust grew from 44,093 to 44,105 lines, embedded tests remained
at 6,574 and physical lines in scope grew from 57,908 to 57,924. The Linux
release suite including ignored tests reported 748 passes and zero failures
(246 unit, 495 CLI and seven native host tests). Formatting, release Clippy,
the beginner walkthrough, stable native tests, installed student, grading,
staging and Conan checks and the separate Boost.Multi and INQ CPU examples
passed. The optional gaps from item 8 remain. Windows and macOS checks
covered dependency graphs only. No cluster access was used.

## Scope

Keep HPC support and package generation in easypp. Preserve module discovery,
Slurm, batch experiments, CMake export, EasyBuild and Spack recipes, and all
existing archive formats. Reduce duplication across these workflows while
retaining their tests and platform coverage. Measure savings across the
whole workspace so moving code between crates cannot count as a reduction.

## Baseline

Count Rust files in `src/` and `crates/` across all platforms. Run the
[optional counter](../.github/scripts/loc.rs) from the repository root.
Pass a checkout or extracted tree as the last argument to compare revisions.

```sh
cargo +nightly -Zscript .github/scripts/loc.rs
```

Nightly Cargo is only needed to run the standalone script. It uses Rust
token spans to count nonblank code lines and reports embedded tests
separately. It recognizes `tests.rs`, top-level modules named `tests`,
`#[test]` functions and `#[cfg(test)]` helpers. It does not inspect the
top-level `tests/` directory or expand macros. New test conventions may
require updating these rules.

The original cloc estimate of 39,598 production Rust lines at `189fe39`
undercounted code. For example, cloc 2.10 interpreted a comment opener
inside a string in [source.rs](../crates/core/src/source.rs) as a comment.
The table uses the Rust counter for both revisions. Another 976 code lines
in other languages, manifests and templates were counted separately with
`cloc --timeout=30 --force-lang=C++,in src crates` at the baseline.

| Production Rust | `b559aaa` | `189fe39` | Change over 100 commits |
| --- | ---: | ---: | ---: |
| build | 8,587 | 9,518 | +931 |
| deps | 5,262 | 6,732 | +1,470 |
| packaging | 4,143 | 5,422 | +1,279 |
| CLI | 3,784 | 4,024 | +240 |
| core | 3,492 | 4,249 | +757 |
| experiments | 2,843 | 2,839 | −4 |
| hpc | 2,538 | 2,538 | 0 |
| provision | 1,797 | 1,956 | +159 |
| platforms | 1,388 | 1,387 | −1 |
| runner | 1,186 | 1,198 | +12 |
| **Total** | **35,020** | **39,863** | **+4,843** |

Production Rust grew 13.8% in this window. Dependency resolution, packaging
and builds account for 3,680 of the added lines. Keep the existing crate
boundaries and aim to make each decision once across consumers.

## Work in priority order

- [x] **HIGH · Named debug targets.** At the baseline, a program whose only
  source is generated runs with `run demo`, while `debug demo` reports
  `no program named 'demo'. Available: demo` or debugs a same-named test.
  Use the declared outputs for selection. Verify program precedence, fallback
  to tests, exclusions, one planning pass and isolation of unrelated jobs.
  See [selection tests](../tests/cli/build_selection.rs).
- [x] **HIGH · Project inventory.** Share executable enumeration and
  file selection across [discovery](../crates/build/src/project.rs), test
  listing and [HPC prerequisites](../crates/deps/src/requirements.rs).
  Preserve the broader search for shared headers during unfiltered HPC
  scans. Apply vendor exclusions before collecting header search paths.
  Use the discovered exclusions for CLI suggestions, package headers
  and recipe inputs.
- [x] **HIGH · Command preparation.** [select_targets](../src/main.rs)
  chooses components and executables together. One command match pairs
  dependency policy with generator mode. Recipes export the generator graph,
  binary packages build the selected programs and frozen builds skip planning.
  Keep [watch](../src/watch.rs) separate because it refreshes inputs on
  each edit. [Doctor](../src/doctor.rs) inspects sources without provisioning.
- [x] **HIGH · Header resolution.** [System](../crates/deps/src/system.rs)
  streams package matches for builds and HPC probes. Explanations use the
  same selection rules and keep alternatives for display. The selected
  provider is cached for subsequent requests in the same scan. HPC still
  verifies usability separately. CMake and pkg-config share the search for
  nested SDK headers. [CUDA detection](../crates/build/src/project/include_probe.rs)
  checks provider pins only for the two runtime header names.
- [x] **HIGH · Qt resources in shared libraries.** The
  [exporter](../crates/packaging/src/export.rs) now uses the same
  [resource inputs](../crates/deps/src/codegen/inputs.rs) as native builds.
  Shared libraries carry their resources. Static programs inherit resources
  from libraries without named QML modules. The native installer and exporter
  share [CMake target options](../crates/packaging/src/package.rs).
- [x] **MEDIUM · Native and CMake source classification.** Discovery, CLI
  reports and [CMake targets](../crates/packaging/src/export.rs) share
  [Library::has_objects](../crates/build/src/project.rs). Debug builds
  check the classification against [native generator outputs](../crates/build/src/builder/plan.rs).
  CMake keeps its whole-archive handling for named static QML modules.
- [x] **MEDIUM · Diagnostics.** [Compiler and linker hints](../crates/build/src/hints.rs)
  honor project exclusions. Missing headers in the same compiler output
  share one file list. Linker hints use the vendor component layout.
  UTF-16 advice checks the file named in the compiler diagnostic.
- [x] **LOW · Common utilities.** Replaced [bundle hashing](../crates/packaging/src/bundle.rs)
  with [digest_file](../crates/core/src/generated.rs). The file is still opened with
  `File::open`. The archive test now finds Info-ZIP via PATH.
- [x] **INFO · Measurement and scope.** The standalone counter reproduces
  the filtered baseline. Compare each change with its own baseline and
  record affected checks. Treat 37k production Rust lines as an exploratory
  goal. Do not gate CI on it or remove tests, diagnostics, recovery or
  platform support to reach it.

## Local verification on Linux

### Target discovery at `450ec20`

The new regression first ran the wrong generator. The fix shares target
discovery with test listing and reuses the plan if an HPC scan requests
it early. The test checks a single planning pass, program precedence
and fallback after exclusion.
A separate manual check launched a generated-only program from a subdirectory
with a stub debugger, both with and without the HPC scan.

The next three regressions failed before the inventory changes. A Markdown
example loaded an unnecessary Lmod module and wrote a lock file, an excluded
vendor hid a missing dependency, and `run missing` suggested an excluded
program. They now pass.

The patch passed 204 release unit tests, 55 targeted CLI
tests and seven native host tests on stable Rust. This includes all 11 HPC
and six package tests. Selection, generator, beginner and native host tests
ran outside the sandbox because LeakSanitizer needs process tracing.
Workspace formatting and release Clippy passed.

The Rust counter measured **39,861 production lines** at `450ec20`,
two fewer than the baseline. CLI and packaging removed 39 lines combined.
Build, core and HPC added 37. The counter also passed a small fixture with
a comment opener in a string, a block comment, and standalone and inline tests.

### Command preparation and header resolution at `f0a1f8d`

The counter measured **39,856 production lines**, down three in the CLI and
two in dependencies since `450ec20`. Moving target selection out of
`run_action` shortened that function by 67 lines. The workspace count
includes the new helper.

A fixture with both a Qt 5 package and a CMake target reproduced a missing
provider path in `info --explain`. The [regression test](../crates/deps/src/system.rs)
now checks the selected target, its header path and the unsupported alternative.
The resolver also reuses the compiler header directory when checking known
providers and inferring a library from the header name.

Run all unit tests, including the CLI binary, with
`cargo test --locked --release --workspace --lib --bins -- --include-ignored`.
All 204 passed (196 library and eight CLI), with zero ignored or filtered.
Formatting, release Clippy across all targets, 147 targeted CLI tests
including the beginner walkthrough, and seven stable native host tests
passed. The installed student and Conan smoke tests passed with a temporary
installation and a fresh Conan cache. The full integration suite including
ignored tests remains outstanding.

### Header searches at `1222d9b`

The counter measured **39,846 production lines**, down ten from `f0a1f8d`
and 17 from the original baseline. The new and extended unit tests add 44
lines to the separate embedded test count.

In an isolated project, two pkg-config files provided the same header from
versioned include folders. With `strace` on the CLI process, `info --explain`
made six file status calls for those two paths at `f0a1f8d`, then two after
the change. The output was byte-for-byte identical, including the winning
version, header path and alternative. This measures file lookups in one
fixture. It does not establish a general build speedup.

The [provider tests](../crates/deps/src/system.rs) compare independent
build and diagnostic lookups and check nested pkg-config and CMake folders.
The [CUDA test](../tests/cli/cuda.rs) exercises each runtime header with the
feature disabled and enabled on a compiler path without nvcc. In a separate
manual check, `info --explain` selected a pinned pkg-config provider for
`cuda_runtime_api.h` and the C program built and ran with its header.

All 205 workspace unit tests passed in release mode, including the CLI
binary, with zero ignored or filtered. The targeted run passed 150 CLI tests
and seven native host tests on stable Rust. Formatting, release Clippy and
the installed student and Conan smoke tests passed. This run reused the
isolated Conan cache from the previous check.

Two normally ignored [Qt tests](../tests/cli/desktop.rs) also passed
with Qt 6.12.1. They cover resource regeneration and named QML libraries
under static and shared linkage in native and exported CMake builds.
The full integration suite including ignored tests remains outstanding.

### Qt resource ownership after `1222d9b`

An application found its QRC and anonymous QML files in both build trees.
An independent pkg-config client lost both after installation. The export
had put them in the executable and installed no library. The native install
provided a library, but Linux linkers could discard it under `--as-needed`
when the client had no symbol reference.

The [regression test](../tests/cli/desktop.rs) links independent CMake and
pkg-config consumers against both installations. It also checks two libraries
with anonymous QML resources. Giving each bundle a target-specific identifier
prevents their registration symbols from colliding. On Linux, pkg-config
scopes the linker override to each resource library. CMake propagates
`--no-as-needed` to the consuming link command.

The Rust counter measured **39,837 production lines**, down nine since
`1222d9b` and 26 since the review began. All 205 release unit tests passed
with zero ignored or filtered. Formatting, release Clippy, 72 targeted CLI
tests, seven stable native host tests and nine Qt tests passed. Two of
the Qt tests also ran in the CLI selection. The shader test passed outside
the sandbox after LeakSanitizer reported that process tracing was blocked.
The installed student and Conan smoke tests passed using the existing
temporary Conan cache. The full integration suite and native macOS and
Windows runs remain outstanding.

### Generated libraries and diagnostics after `1222d9b`

A library built entirely by moc produced an archive, but `info` called it
header-only and a private dependency on it disappeared from the installed
pkg-config file. A client failed to link `Model::staticMetaObject`. The client
now links and runs. A manual CMake install also produced the required archive
and no archive for a library containing only a Designer form. The native
plan check caught one more case during development. A vendor example with
its own main function included its moc output, so that output could not
contribute a separate object. The planner and classifier now use the same
[Qt rule](../crates/deps/src/qt.rs).

The [installation tests](../tests/cli/desktop.rs) also exercise a shared
library containing only a GLib resource and an inline API. The installed
CMake consumer initially failed to find the resource. CMake and pkg-config
clients now find it after both native and CMake installation.

The [diagnostic regression](../tests/cli/beginner.rs) first recommended a
header in an excluded library. Excluding one header in an active library
also produced a misleading discovery warning. Both paths now honor the same
exclusions. The linker hint identifies the active declaration and ignores
examples in Markdown. In a separate check, GCC and Clang both produced a
hint naming the affected UTF-16 file.

On Linux, formatting, release Clippy, all 205 release workspace unit tests,
171 targeted CLI tests and seven stable native host tests passed. The CLI
selection included normally ignored desktop cases, HPC and package tests.
After the vendor and individual exclusion fixes, all 205 unit tests and
57 affected CLI tests passed again, along with formatting, release Clippy
and both installed smoke tests. The full integration suite and native macOS
and Windows runs remain outstanding.

### Latest experiment logs after `24d4c2f`

[History](../crates/experiments/src/history.rs) selects the newest regular
file for both backends. It scans existing directory entries and retains one
candidate per scan. An explicit local task still goes straight to its log.
[Slurm](../crates/hpc/src/slurm/batch.rs) owns the filename rules and shares
the restart parser with failed-start detection.

On December 27, two Linux tmpfs runs compared release binaries on a synthetic
100,000-task local array. Each run alternated the binaries and measured six
queries per binary. With only one log present, the median fell from 420 to
14 ms in one run and from 436 to 13 ms in the other. With all logs present,
the medians fell from 504 to 411 ms and from 684 to 506 ms. Direct task
queries took 11–13 ms with either binary. These measurements include startup
and apply to local storage.

Formatting, release Clippy, all 208 workspace unit tests, 58 targeted CLI
tests, the beginner walkthrough, seven native host tests and both installed
smoke tests passed on Linux. The full integration suite, live Slurm and
native macOS and Windows checks remain outstanding.

### Generator requirements after `065aecc`

[Input and Host](../crates/deps/src/codegen/generator.rs) let each generator
declare its requirements and share command planning between native builds
and CMake exports. The [lookup fix](../crates/deps/src/system.rs) keeps
normalized pkg-config names for desktop generators, exact package names
for Protobuf, and installed CMake targets as a fallback for SOAP.

| Revision | Production Rust | Embedded tests |
| --- | ---: | ---: |
| Crate guides at `8fbeb3c` | 40,072 | 5,721 |
| Generator refactor at `065aecc` | 39,963 | 5,774 |
| Lookup fix at `51e66f5` | 39,980 | 5,803 |

On Linux, three new regressions failed before the fix and passed afterward.
Formatting, release Clippy, 214 workspace unit tests, the beginner walkthrough,
seven native host tests and both installed smoke tests passed. The two
targeted release CLI runs reported 106 passes. Missing `wsdl2h` limited
gSOAP coverage. The full integration suite and native macOS and Windows
checks remain outstanding.

### Generated resource dependencies after `51e66f5`

The [native build](../crates/build/src/builder/plan.rs) checks declared
inputs and paths from generator dependency files together. It reads the
new dependency file after generation so the next check uses the current
asset list. The [CMake export](../crates/packaging/src/export.rs) uses one
table to select and invoke dependency file helpers for GLib, Qt shaders
and Protobuf.

The [GLib test](../tests/cli/desktop.rs) checks the embedded bytes after
changing direct and indirect symlinks to older assets. The
[CMake helper](../crates/packaging/src/export/depfile_paths.cmake)
tracks directories containing those links. Creating an unrelated file in
one of those directories triggered one extra rebuild in a Linux Ninja
fixture. Removing the asset from the manifest stopped tracking its link.

At `66aff8f` the Rust counter measured **40,005 production lines**, up 25
from `51e66f5`. The GLib helper added 37 lines outside the Rust count.
Sharing the link check with Protobuf and Qt shaders added nine CMake lines
across the three helpers. The shader scanner keeps each include path for
link tracking and scans each resolved file once.

On Linux with Ninja, both new regressions failed at `66aff8f` and passed
after the change. Unix Makefiles also rebuilt the shader pack and bindings
after a redirect and skipped generation on the next build. Formatting,
release Clippy, 214 workspace unit tests, the beginner walkthrough, seven
native host tests and both installed smoke tests passed. Two targeted
release CLI runs reported 121 passes. Missing `wsdl2h` limited gSOAP
coverage. The full integration suite and native macOS and Windows checks
remain outstanding.

### Qt resource manifests after `ec1c253`

[Qt discovery](../crates/deps/src/qt.rs) uses the existing XML reader to
identify resource paths for automatic QML bundles and native rebuilds.
In two Linux CMake exports, a commented-out entry removed `Main.qml`
from the automatic bundle, and CDATA left `Legacy.qml` in both bundles.
After the fix, only `Main.qml` was automatic in each export.

The [Qt Quick test](../tests/cli/desktop.rs) and the resource path unit
test failed before the fix and passed afterward. A native fixture used
XML escapes for one asset path and CDATA for another. Editing either
asset updated its embedded bytes. Editing a file mentioned only in a
comment and repeating an unchanged build both skipped resource generation.
Production Rust increased by seven lines to **40,012**.

On Linux, formatting, release Clippy, all 215 workspace unit tests,
63 targeted release CLI tests, the beginner walkthrough, seven native
host tests and both installed smoke tests passed. The Conan smoke test
reused its isolated cache. The full integration suite and native macOS
and Windows checks remain outstanding.

### Generator queries after `a2d0cf1`

Checking whether a generator had inputs built a list of every file and
import. Asking about one tool also formatted the diagnostic paths for all
tools. [Generators](../crates/deps/src/codegen/generator.rs) now check
for inputs directly and yield tool requirements in order. The
[resolver](../crates/deps/src/codegen/tools.rs) borrows each input path
and formats it only when reporting a missing tool.

In a Linux release fixture with 1,000 Protobuf schemas, only the last
schema needed gRPC. A counting allocator measured ten rounds of six
queries after discovery. Each round checked for generated sources,
resources, an empty component, protoc, the gRPC plugin and Qt tools.
Allocation and reallocation calls fell from 60,870 to 30. The remaining
calls allocate one iterator per tool query in this fixture. This measures
the queries in isolation. Production Rust grew by seven lines to **40,019**.

With `grpc_cpp_plugin` missing, both binaries named `service.proto` in
the error. Removing `protoc` as well produced an error naming the first
schema, `message.proto`. Both diagnostics matched byte for byte.
Clean CMake exports also matched byte for byte in four projects covering
Qt TS and PO catalogs, gRPC and Bison.

On Linux, formatting, release Clippy, all 216 workspace unit tests, the
beginner walkthrough, seven native host tests and both installed smoke
tests passed. The targeted release CLI run reported 74 passes. Missing
`wsdl2h` limited gSOAP coverage. The full integration suite and native
macOS and Windows checks remain outstanding.

### Generator package resolution after `8e3010e`

Each [generator](../crates/deps/src/codegen/generator.rs) declares package
names with the lookup rule each one needs. [Component discovery](../crates/deps/src/codegen/inputs.rs)
resolves the first occurrence of each pair. The first input still supplies
the path for missing-package errors. A normalized Qt match cannot satisfy
KD SOAP's requirement for an exact name or an installed CMake target.
The [build](../crates/build/src/project.rs) still merges the results with
dependencies from headers and libraries.

A Linux release fixture counted allocations and reallocations during one
call to `Inputs::packages`. Every schema requested gRPC. The count excludes
schema discovery and linking.

| Schemas | Calls before | Calls after | Entries before | Entries after |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 8 | 5 | 2 | 2 |
| 10 | 56 | 5 | 20 | 2 |
| 1,000 | 5,012 | 5 | 2,000 | 2 |

Production Rust increased by 21 lines to **40,040**. Clean CMake exports
matched byte for byte and `easypp info` listed the same system dependencies
in four projects. Two combined Qt resources with TS or PO catalogs. The
others used two gRPC services and a GLib resource with GDBus, respectively.

Formatting, release Clippy, all 218 workspace unit tests, the beginner
walkthrough, seven native host tests and both installed smoke tests passed
on Linux. The targeted release CLI run reported 74 passes. Missing
`wsdl2h` limited gSOAP coverage. The full integration suite and native
macOS and Windows checks remain outstanding.

### Compiler options after `93e4b43`

| Finding | Evidence and change |
| --- | --- |
| MEDIUM · Header discovery and cache | Separate scanners could count the filename in `--include -Ifile` as a directory. [Core](../crates/core/src/toolchain.rs) consumes operands once. Discovery keeps ordinary include directories and the [cache](../crates/build/src/cache.rs) also tracks system and framework paths. |
| MEDIUM · Frozen reports | [Reports](../crates/build/src/report.rs) expanded response files three times and could report a forced filename as a sysroot. One pass keeps the previous order of the three path groups. |
| MEDIUM · ABI checks | [ABI selection](../crates/build/src/project/abi.rs) could interpret a directory named `-fshort-enums` as an ABI setting. Only standalone options and macro definitions participate now. |
| HIGH · CMake rule paths | [Export](../crates/packaging/src/export.rs) left relative paths in long options and joined forced includes relative to the build directory. The [fixture](../tests/cli/editor_tools.rs) failed to find `extra/macros.h` before the fix. |
| HIGH · Qt preprocessing | [moc](../crates/deps/src/qt.rs) emitted a signal C++ had excluded with `--undefine-macro`. The [fixture](../tests/cli/desktop.rs) also edits a nested header. AUTOMOC derives common definitions directly from parsed arguments. |

### Generator execution after `b0cc454`

- **MEDIUM · Step identity.** [Steps](../crates/deps/src/codegen.rs) keep
  the tool separate from the progress label. Renaming a step no longer
  changes CMake helper selection or native dependencies. The metadata
  collection stage stays separate from preprocessing individual Qt inputs.
- **HIGH · Dependency files.** The [build](../crates/build/src/builder/plan.rs)
  delegated literal path parsing to the generator tool. The last path
  could contain a newline, and CRLF continuations joined several inputs
  into one name. Native and [exported](../crates/packaging/src/export/depfile_paths.cmake)
  builds preserve spaces and handle both line endings.
- **HIGH · Duplicate outputs.** Two [Qt sources](../tests/cli/desktop.rs)
  wrote the same `view.moc`. Before the fix one compiled against the
  other's class. Native builds now check primary and additional outputs
  together with generated text files before launching built-in steps.

### Export, installation and discovery after `fe1b9c0`

- **HIGH · CMake literal checks** (`175bfa7`). Both the
  [Flex](../tests/cli/grammar.rs) and [moc-only](../tests/cli/desktop.rs)
  fixtures produced a CMake list from a single compiler argument containing
  a semicolon. Export now checks compile rules for grammar and moc inputs
  before writing files.
- **MEDIUM · Generator inputs** (`c6fc01d`). [File enumeration](../crates/deps/src/codegen/generator.rs)
  streams each primary path followed by its imports. CMake validation can
  stop on a bad path without collecting later inputs of the same kind.
- **MEDIUM · Published headers** (`c6fc01d`). [Installation](../crates/deps/src/codegen/inputs.rs)
  checks the public directory once per generator and skips private outputs.
  Protobuf and GDBus produce header paths on demand. A unit test checks
  both ordinary and gRPC headers in declaration order.
- **MEDIUM · Dependency ordering** (`8bfc16e`). [Discovery](../crates/build/src/project.rs)
  resolves direct header companions once per executable. Libraries and
  executables deduplicate borrowed dependencies by first use. Compile
  and runtime lists still differ when a library has private dependencies.

### Editor refresh after `8bfc16e`

**HIGH · External generator inputs.** [Watch](../src/watch.rs) tracked
external SOAP schemas explicitly. Editing a text file outside `src/`
referenced through `../../../banner.txt` left the generated Qt resource
unchanged. Watch now gets declared inputs from the [build plan](../crates/build/src/builder/plan.rs),
including paths with parent components. It skips paths rooted in the build
directory. The [regression](../tests/cli/desktop.rs) checks the generated
C++ contents after editing only the asset.

### Linux verification through `61832fc`

The thirteen findings after `93e4b43` address compiler options, generator
execution, export, discovery and editor refresh. HPC and package generation
remain supported. The shared parser and new validation increased the total
slightly. Both measurements exclude the top-level `tests/` directory.

| Scope in `src/` and `crates/` | `93e4b43` | `61832fc` | Change |
| --- | ---: | ---: | ---: |
| Production Rust, token counter | 40,040 | 40,061 | +21 |
| Embedded Rust tests, token counter | 5,904 | 5,999 | +95 |
| All tracked files, physical lines including comments and blanks | 52,507 | 52,635 | +128 |

Formatting, release Clippy with warnings denied and all 223 release
workspace unit tests passed. The combined release CLI run started before
the final watcher change and reported 201 passes, including all 11 HPC
and six package tests. All eight watcher tests passed separately on the
updated code. The beginner walkthrough, seven native host tests on stable
Rust and the installed student and Conan smoke checks also passed.

LeakSanitizer required running the affected fixtures outside the sandbox.
KD SOAP used `kdwsdl2cpp-qt6`. Missing `wsdl2h` limited gSOAP coverage.
The full integration suite and native macOS and Windows runs remain
unverified.

### Scoped compile rules after `f5da0c7`

- **HIGH · Frozen builds and watch** (`c58bdd9`). Changing a response file
  for a Flex scanner or a Qt moc header let a frozen build compile different
  code. [BuildInputs](../crates/build/src/project.rs) now pairs each input
  that selects compile rules with its output language. Reports, watch and
  CMake validation use this list. Regenerate reports missing those rules.
- **HIGH · Package ABI** (`c58bdd9`). A scanner could override an SDK's
  `-fshort-enums` with `-fno-short-enums`. [ABI checks](../crates/build/src/project/abi.rs)
  now include generated translation units and reject the conflict before
  compilation. See the [grammar regressions](../tests/cli/grammar.rs).
- **HIGH · Library discovery** (`ebcc6e5`, `1810bb2`). The compiler found
  a local header for a scanner or [Qt slot](../tests/cli/desktop.rs) but
  the linker missed its library. [Discovery](../crates/build/src/project/includes.rs)
  now follows the applicable rule directories, including through shared
  headers. It visits a header once per distinct search path. The
  [two-source regression](../tests/cli/libraries.rs) needs two different
  libraries through the same include name. It also checks a subsequent
  edit that requires macro expansion in only one source (`59f10f2`).
- **MEDIUM · Repeated response file reads** (`ebcc6e5`, `ae7adde`).
  [Cache checks](../crates/build/src/cache.rs) parse include roots, sysroots
  and forced headers together. Discovery expands each set of rule arguments
  once per scan. [Reporting](../crates/build/src/report.rs) resolves search
  paths once per language and ordered option list in each component.

On Linux, one compile rule covered a directory of 32 C files. All used
`@options.rsp` containing `-Iinclude -include app.h`. After an initial build,
`strace -f` counted opens of that file across the process tree with
`CCACHE_DISABLE=1`. The measurements describe file access only.

| No-op command | `c58bdd9` | `1810bb2` |
| --- | ---: | ---: |
| `easypp build --release -j1` | 160 | 97 |
| `easypp build --release -j1 --report` | 257 | 100 |

Across `src/` and `crates/`, production Rust grew from 40,061 to 40,105
lines (+44) between `f5da0c7` and `59f10f2`. Embedded tests stayed at
5,999 lines. All tracked files in scope grew from 52,635 to 52,695
physical lines (+60). The six new CLI regressions live under `tests/`.

Formatting, release Clippy with warnings denied and all 223 release
workspace unit tests passed on Linux. Two filtered release CLI runs
reported 253 distinct passes, including 11 HPC and six package tests.
The expanded macro regression also passed separately. The beginner
walkthrough, seven stable native host tests and installed student and
Conan smoke checks passed. KD SOAP used `kdwsdl2cpp-qt6`. The gSOAP
fixture skipped generation because `wsdl2h` was missing. The full
integration suite and native Windows and macOS runs remain unverified.

### Compiler search order after `97486d0`

- **HIGH · Generated source flags** (`509a4ea`). A Flex scanner and a Qt
  slot compiled against a different header from the one selected during
  discovery. The [build plan](../crates/build/src/builder/plan.rs) had
  copied scoped options into component flags, ahead of environment flags.
  Each [compile unit](../crates/build/src/builder/compile.rs) now carries
  the path that selects its rules. Generated and handwritten sources apply
  those rules at the same point. The [Flex](../tests/cli/grammar.rs) and
  [Qt](../tests/cli/desktop.rs) tests put an error in the lower-priority header.
- **HIGH · Missing libraries** (`98c3910`). In a mixed C and C++ program,
  both files compiled but neither library linked. [Discovery](../crates/build/src/project/includes.rs)
  now follows the applicable driver and language options through shared
  headers. [Two tests](../tests/cli/libraries.rs) cover separate C and C++
  search paths, response files and a driver path ahead of `src/libs`.
- **MEDIUM · Unnecessary module loads** (`98c3910`). The
  [HPC scan](../crates/deps/src/requirements.rs) loaded `io/Archive/1`
  with archive support disabled when only `CXXFLAGS` located the header.
  Both scans now use the [toolchain's include directories](../crates/core/src/toolchain.rs).
  The [Lmod fixture](../tests/cli/hpc.rs) checks disabled and enabled builds.

Through `98c3910`, production Rust grew from 40,105 to 40,175 lines (+70).
Embedded tests stayed at 5,999. Physical lines in `src/` and `crates/`
grew from 52,695 to 52,769 (+74). The 32-source check above still measured
97 response-file opens without a report and 100 with one.

Linux checks passed for formatting, release Clippy, all 223 workspace
unit tests, 255 selected release CLI tests, the beginner walkthrough,
seven stable native host tests and both installed smoke tests. The CLI
selection included all 11 HPC and six package tests. Missing `wsdl2h`
limited gSOAP coverage. The complete integration suite and native Windows
and macOS runs remain unverified.
