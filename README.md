# easypp

A zero-configuration build tool for small C and C++ projects. There is no
build file: the folder layout is the configuration.

```text
project_root/
    src/
        thirdparty/          third-party headers, added with -isystem
        libs/
            static_lib1/     -> build/<profile>/lib/libstatic_lib1.a
            static_lib2/
        bin/
            first_exec.cpp   -> build/<profile>/bin/first_exec
            second_exec/     a folder = one multi-file executable
        tests/
            first_test.cpp   -> passes when it exits with 0
```

```sh
easypp new hello && cd hello
easypp run                # build and run (pick one with `easypp run <name>`)
easypp test               # build and run src/tests: in parallel, 60 s limit each
easypp debug [name]       # build and start a program or test under lldb
easypp fmt [--check]      # format with clang-format (--check: report only)
easypp lint                # check for common bugs with clang-tidy
easypp export-cmake       # write a CMakeLists.txt that builds the same way
easypp build --release    # -O2 -DNDEBUG instead of -O0 -g
easypp info               # what was discovered, and what links to what
easypp doctor             # check the toolchain and project dependencies
easypp clean
```

Run `easypp --help` to list commands. Use `easypp help run` for a command's
options or `easypp help deps add` for a nested command.

`easypp doctor` works before you create a project. Inside a project it also
checks the tools and libraries it can infer from the sources, including Qt,
OpenMP, CUDA, and Conan setup. It reports required fixes without creating
project build files or installing packages. Use `--release` to check the
Release profile.

## How it works

- **Libraries**: every folder in `src/libs/` is a library made of its source
  files. Libraries are static by default. A folder with only headers produces
  no library file.
- **Linking**: easypp reads the `#include`s. When `first_exec.cpp` includes
  `"static_lib1/lib1_header.hpp"`, it links `static_lib1`, plus whatever
  `static_lib1` includes from other libraries, in the right static-link order.
  Circular dependencies between libraries are reported as errors.
- **Include paths**: only `src/libs` is on the include path, so a library's
  header is always written with its folder: `#include "static_lib1/lib1_header.hpp"`.
  Inside a library, its own headers can be included as `"lib1_header.hpp"`
  (quoted includes are found next to the including file). Writing a bare
  `"lib1_header.hpp"` elsewhere gets a warning naming the right form. Each
  `src/thirdparty/<x>/` folder (or its `include/` sub-folder) goes on with
  `-isystem`, so warnings from third-party code don't break the build. A
  third-party folder with `.c`/`.cpp` files (in it or its `src/`) is compiled
  into a library, in the GNU dialect and without warnings, and linked into
  whatever includes its headers; files defining `main()` and folders such as
  `examples/` or `tests/` are left out. The
  system's default include and library folders are used as usual.
- **C++ named modules**: put interfaces and partitions (for example, `.cppm`
  files) next to the other sources in a library or multi-file executable.
  `import name;` discovers the provider and links its library. Clang builds
  compiled module interfaces before their importers, and interface changes
  invalidate dependent objects. See the [modules example](examples/modules/README.md).
  When source declarations identify a named-module project, easypp also uses
  `clang-scan-deps` if installed to discover imports in included headers and
  select imports from the active preprocessor branches. It falls back to
  source-text discovery for units Clang cannot scan before generation.
  Changing the Clang executable invalidates cached compiled interfaces.
  Named modules supplied by external packages are outside the current support.
- **Standard library modules**: `import std;` and `import std.compat;` use the
  module sources supplied by Clang's selected C++ standard library. Easypp
  discovers them from its installed JSON manifest and compiles only the
  modules a build needs. See the [standard modules example](examples/std-module/README.md).
  CMake export for these imports requires CMake 4.5 or newer and Ninja.
- **C++ header units**: `import "header.hpp";` and `import <array>;` compile the
  header as a Clang PCM. The same discovery rules used for includes determine
  library dependencies. Changes to the imported header or its textual includes
  rebuild the unit. See the [header units example](examples/header-units/README.md).
  Imports must be written directly in C++ source files. CMake export cannot
  export projects that use header units.
- **System libraries** (Linux): `#include` a system header and easypp
  links the library that provides it. It checks these rules in order:
  1. A pkg-config package named like the header: `<SDL2/SDL.h>` → `sdl2`,
     `<curl/curl.h>` → `libcurl`, `<GLFW/glfw3.h>` → `glfw3`, `<zlib.h>` → `zlib`.
  2. A package whose own include folder holds the header: `<SDL.h>` is in
     `/usr/include/SDL2`, `<gtk/gtk.h>` in `/usr/include/gtk-4.0`. If several
     packages match, it prefers the base, newest-looking one (gtk4).
  3. A `lib<name>.so`/`.a` in the compiler's library folders or `/usr/local/lib`,
     `/usr/lib64`, ...: `<pthread.h>` → `-lpthread`. For `<prefix/module...>`
     it tries `lib<prefix>_<module>` first, which covers compiled Boost
     libraries: `<boost/json.hpp>` → `-lboost_json`. Libraries outside the
     linker's default folders get `-L` and an rpath.
  4. `<math.h>` → `-lm`.
  5. OpenMP: `<omp.h>` or any `#pragma omp` line adds `-fopenmp` to compiling
     and linking.

  Header-only libraries (`<nlohmann/json.hpp>`) link nothing. The flags come
  from `pkg-config`, which also follows `Requires:`. Without `pkg-config` they
  are read from the `.pc` file. Package `-I` flags become `-isystem`. Each
  library or executable gets only the flags of the system libraries it uses,
  directly or through the internal libraries it uses. System libraries are linked with
  `-Wl,--as-needed`, so an unnecessary guess is dropped by the linker.
  `easypp info` shows what was picked.
- **Qt 6** (Qt 5 is not supported): `<QtWidgets/...>`, `<QtWidgets>` or a bare `<QPushButton>`
  links the right module, and pkg-config brings in the modules it needs (Core,
  Gui). Anything using Qt is compiled with `-fPIC`, which Qt requires. Code
  generation needs no setup either:
  - **moc**: a header with `Q_OBJECT`, `Q_GADGET` or `Q_NAMESPACE` gets
    `moc_<name>.cpp`, compiled into its library or program. A `.cpp` with
    `Q_OBJECT` gets `<name>.moc`, for `#include "<name>.moc"` at its end.
  - **uic**: `form.ui` gives `ui_form.h`, generated before anything compiles.
  - **rcc**: `res.qrc` gives `qrc_res.cpp`. For a library, the resources are
    linked straight into each program that uses it (in a static archive they
    would be dropped), and editing a file the `.qrc` lists regenerates it.
  - **QML**: a C++ executable directory containing `.qml` files gets an
    automatic resource bundle. For example, `src/bin/app/qml/Main.qml` is
    available at `qrc:/qml/Main.qml` to `QQmlApplicationEngine`. The bundle
    preserves relative paths and includes `.js`, `.mjs`, and `qmldir` files.
    Libraries use `qrc:/libs/<library>/` as their resource prefix. Use a
    `.qrc` for additional assets or custom aliases. CMake exports use the
    same resource URLs. See [the Qt QML example](examples/qt-qml).
    For automatic C++ type registration, put a `module Your.Uri` declaration
    in the executable's `qml/qmldir` and annotate C++ types in headers with
    `QML_ELEMENT` or `QML_NAMED_ELEMENT`. easypp registers the module at version
    1.0, embeds it under `qrc:/qt/qml/`, and runs `qmllint` for it through
    `easypp lint`. See the [named module example](examples/qt-qml-module).
    If a QML app fails to start because Qt reports a missing import,
    `easypp run` names the module and explains how to make it available.

  Generated files go to `build/<profile>/gen/`, which is on the include path of
  the component and of everything that uses it. The tools are found through
  pkg-config (`/usr/lib/qt6/moc` and so on), not PATH.
- **Compilers**: `.c` files use `clang -std=c17`; `.cpp`/`.cc`/`.cxx` files use
  `clang++ -std=c++23`. Executables that contain any C++ are linked with clang++.
  The warning flags are `-Wall -Wextra -pedantic -Werror`.
- **KDE Frameworks 6**: installed KDE imported-target metadata supplies include
  paths and public library dependencies when no pkg-config package is available.
  This reads literal system export properties, without invoking CMake or requiring
  a project build file. `.kcfgc` files are discovered beside sources: their `File=`
  schema is passed to `kconfig_compiler_kf6`, generating `.h`/`.cpp` files before
  moc and compilation. Schema/options edits and missing generated outputs trigger
  regeneration. Generated files stay under `build/<profile>/gen/`.
- **Runtime data**: put shared assets under `data/<application>/`.
  `easypp run` and `easypp debug` prepend the project's `data/` to `XDG_DATA_DIRS`.
  See `examples/kmines` for an imported KDE application using these conventions.
- **GLib resources**: a `.gresource.xml` manifest runs `glib-compile-resources`.
  Changes to listed files regenerate the C source, which links directly into
  executables so registration runs at startup. See `examples/vte` for the
  upstream VTE GTK 4 demo.
- **Moving on to CMake**: `easypp export-cmake` writes a CMakeLists.txt in
  which every folder is the target it was: libraries with their links and
  include paths, programs, CTest tests with the same timeout, pkg-config
  packages, OpenMP, Qt 6 (AUTOMOC/AUTOUIC/AUTORCC), the same warnings and the
  debug sanitizers. All the examples build and pass their tests with it.
- **Formatting and linting**: `easypp fmt` formats the project's own code
  (WebKit-like: four spaces, braces on every body, 120 columns) and
  `easypp lint` runs clang-tidy with checks that find real bugs (use after move,
  unchecked conversions, exceptions escaping, ...) without style nagging.
  `easypp new` writes these settings as `.clang-format` and `.clang-tidy`, so
  the editor agrees with the commands; a project's own files always win.
- **Tests**: each program in `src/tests` is a test that passes when it exits
  with 0. Tests run in parallel (`-j`), each with a time limit (`--timeout`,
  60 s by default), and only failing tests show their output. GoogleTest and
  Catch2 work out of the box: a test that includes them without defining
  `main()` is linked with `gtest_main` or `catch2-with-main`.
- **Errors explained**: after a compiler or linker error, easypp adds `help:`
  lines in plain language. A missing header gets the right `"library/header"`
  form, a note that Qt 5 is unsupported, or this distribution's command to find
  the package that provides it. An undefined reference is matched against the
  project: declared but never defined, defined with a different signature,
  a class member or destructor without a body, a missing `main()`, or a
  function from a library whose header is not included.
- **Sanitizers in debug builds**: debug builds use AddressSanitizer and
  UndefinedBehaviorSanitizer (`-fsanitize=address,undefined`, with undefined
  behaviour fatal). Out-of-bounds access, use-after-free, leaks and signed
  overflow stop the program with a report naming the source line. Leaks that
  GUI and system libraries (GTK, Qt, SDL, fontconfig, Mesa, ...) keep until
  exit on purpose are suppressed, so reports are about your code. Release
  builds have no sanitizers; `--no-sanitize` turns them off in debug.
- **Builds are incremental and parallel**: clang depfiles track headers,
  and anything whose flags changed is rebuilt.
  `compile_commands.json` is written at the project root (where clangd, VS Code
  and CLion look) on every build. `easypp watch` keeps it up to date while you
  edit: adding a file, a library or a system `#include` updates it within half
  a second, without building. In Qt projects it also runs moc, uic and rcc, so
  a new `ui_form.h` exists as soon as `form.ui` is saved.
  Commands that update one project take turns, including builds, watch
  refreshes, and cleanup.
- easypp uses a **compiler cache** automatically when `ccache` or `sccache`
  is on `PATH`. With both installed, easypp uses `ccache` for ordinary compilation
  and `sccache` for C++ modules and header units. Module cache entries are
  scoped to a checkout because compiled interfaces can embed absolute paths.
  When neither is available,
  the first compilation prints `Missing cached build, building from scratch`.
  Compiler cache entries can be reused after `easypp clean`.
- **Discovery cache**: `build/easypp.db` (an embedded Turso database) stores the
  compiler's search paths, the parsed pkg-config index, which system library
  each header maps to, and each source file's `#include` list. The first build
  fills it, which takes about 0.2 s longer. Later runs skip detection, so a
  no-op build takes about 10 ms instead of about 100 ms. The system part is
  redone when clang, pkg-config, `PKG_CONFIG_PATH` or any include, library or
  pkg-config folder changes. `--no-cache` ignores the cache, and `easypp clean`
  deletes it.

## Bare-metal firmware

Put each firmware image in `src/firmware/<board>/`. easypp currently supports
QEMU's Cortex-M3 `mps2-an385` board with the Arm bare-metal GCC toolchain
(`arm-none-eabi-gcc` and `arm-none-eabi-g++`). Firmware targets are
freestanding and use the compiler runtime with C++ exceptions and RTTI disabled.

```sh
easypp build --board mps2-an385
easypp run --board mps2-an385
```

Without `--board`, `build` builds the discovered board folders. `run` infers
the board for a firmware project with one board folder. In a mixed project,
use `--board` to select firmware for `run`. Libraries included from
`src/libs` are compiled for the board and can also have host-side tests.

By default the board profile provides the linker script, vector table, and
reset handler. Startup initializes `.data` and `.bss`, calls the functions in
the preinitialization and initialization arrays, then calls `main()`.

To own the reset sequence, put C, C++, or assembly files in
`src/firmware/<board>/startup/`. This replaces the profile startup for that
board. With the default linker script, define `Reset_Handler` and place the
vector table in `.isr_vector` or `.vectors`. If you also need a different
memory layout, put `link.ld` in the same folder. Custom startup is responsible
for initializing any RAM and C++ constructors its application uses.

See [the firmware ticker example](examples/firmware-ticker/README.md) for
direct UART register access and a timer interrupt.

## Linux kernel modules

Put a standalone module in `src/kernel-module/<name>.c`. For a module with
helper source files, put its C files and headers together in
`src/kernel-module/<name>/`. Exactly one C file in that folder must contain
`module_init`, `module_exit`, and `MODULE_LICENSE` calls. At the top level,
C files without all three calls are ignored. The folder or file stem
determines the module name.

Run `easypp build` with `make` and the development headers for your running
kernel installed. easypp generates Kbuild inputs and delegates compilation to
the kernel build system. The output is
`build/kernel-module/<kernel-release>/<name>.ko`. User-space programs in the
same project still follow the usual layout.

To build for ARM64, pass the configured target kernel's build directory:

```sh
easypp build --target aarch64-linux-gnu --kernel-build /path/to/kernel-build
easypp kernel-test --target aarch64-linux-gnu --kernel-build /path/to/kernel-build
```

The kernel build tree must match the kernel you want to run, including its
generated configuration and symbol metadata. Keep the project and kernel build
paths to ASCII letters, digits, dots, underscores, plus signs, and hyphens so
Kbuild can use them in its Make and shell rules. For `kernel-test`, build
`arch/arm64/boot/Image` from that same tree. The kernel needs module loading
and unloading, initramfs support, and the PL011 serial console for QEMU's
`virt` machine. Any kernel drivers the modules need during the test must be
built into the image or supplied by another project module.

`kernel-test` uses `qemu-system-aarch64`, `cpio`, and an ARM64 GCC sysroot
with static libc to make a small guest initramfs. It loads the project's
modules, unloads them in reverse order, and shuts the guest down. Use
`--timeout SECONDS` to override the default 120-second boot and test limit.
The command prints the location of the guest console log.
Pass `--program NAME` to build a statically linked `src/bin` program and run
it in the guest after loading the modules. Its exit status contributes to the
test result. See the [kernel dice example](examples/kernel-dice/README.md)
for a project with a kernel module, a C++ library, and a client.

## Installing a project

Run `easypp install` to build and install the project's programs, library
artifacts, and runtime data. The system prefix is `/usr/local`, with
executables in `bin/`, libraries in `lib/`, and XDG data in `share/`.
Use `--release` for an optimized build or `--linkage shared` to install
shared libraries.

If a destination file already exists, the install stops before publishing
anything. Use `easypp install --override` to replace existing files in
directories you own. A collision in another user's directory stops the
install even when the process can write there.

Run easypp directly. It rejects invocations carrying sudo's environment
markers before starting any work. Direct root execution remains available
for build environments that run their build steps as root.

easypp backs up existing files before publishing an override. An install
interrupted by Ctrl+C, SIGTERM, or SIGHUP rolls back new files and restores
the backups. If an existing file is a symbolic link, only the link is
replaced. A successful install removes its backups. If the installer is
forcibly killed, the next install into that prefix recovers the interrupted
transaction before proceeding.

Lay out `data/` the same way as `share/`. For example, put desktop files
in `data/applications/`, AppStream metadata in `data/metainfo/`, icons
in `data/icons/hicolor/`, and application assets in `data/<application>/`.
Top-level desktop files, AppStream metadata, and KDE-style
`<size>-apps-<name>.png` icons also go to their standard locations.

If system installation is blocked by permissions, easypp uses `~/easypp`
and writes an executable `~/easypp/launch.sh`. Run it directly when that
prefix has one program, or pass a program name and any arguments. The
launcher sets up the runtime environment and documents how to make the
installation visible to your shell and desktop session. An existing
easypp launcher with the same contents can be reused by other projects.
Installation directories must be real directories so file copies stay within
the selected prefix.

## Shared libraries

Use the same source layout and includes for static and shared builds. On Linux,
`--linkage shared` builds project libraries as `.so` files. It uses
position-independent code and records relative runtime search paths so programs
and tests can find their libraries from any working directory.

```sh
easypp build                          # static archives in build/debug/lib/
easypp build --linkage shared         # shared objects in build/shared/debug/lib/
easypp run --linkage shared
easypp test --linkage shared
```

Build both ways to produce both variants. The flag also works with
`--release`, the ARM64 Linux target, and `export-cmake`. Use
`easypp clean --linkage shared` to remove just the shared build for the
selected target. Plain `easypp clean` removes the entire `build/` tree.
CUDA projects currently use static linkage.

## Conan packages

With pkg-config and Clang installed, add a dependency from the project directory.
Easypp uses Conan 2 on PATH or installs it for your user with pipx or uv.
If no default Conan profile exists, easypp detects a local Clang profile.

```sh
easypp deps add zlib/1.3.1 --release
easypp build --release
```

`deps add` writes the reference to the `[requires]` section of `conanfile.txt`
after a successful install. Adding another version of the same package replaces
its reference. Check the manifest into version control. On a fresh checkout,
`easypp build --release` installs the recorded dependencies before compiling.
`run`, `test`, and `debug` do the same when their dependencies are missing or
the manifest has changed. These commands let Conan build missing binaries.
Conan can execute package recipes and build scripts from the configured remotes,
so use automatic dependency installation with projects and remotes you trust.
Use `easypp deps install --release` to install explicitly, with `--build-missing`
if needed.

Use ordinary includes such as `#include <zlib.h>`. Conan generates pkg-config
metadata under `build/conan/release/`. Omitting `--release` selects a separate
Debug installation from the same manifest. The manifest pins direct
requirements. Commit a Conan lockfile as well to pin the resolved recipe graph.
Configure exported CMake builds for the profile used to run `easypp export-cmake`.

See [the compressed JSON example](examples/conan-json/README.md) for zlib,
nlohmann/json, and GoogleTest in one project.

## Building easypp

```sh
cargo install --path .
```

The [code map](CODEMAP.md) covers the Cargo workspace, how commands reach the
build engine, and where to make changes.

Use `cargo test -p easypp-build` to test the build engine on its own.
Run `cargo test` from the repository root after installing the dependencies
listed in the [CI workflow](.github/workflows/ci.yml). The test suite
copies every project under `examples/` into a temporary directory, builds it
from scratch, and runs its tests. The Conan example installs the dependencies
recorded in its manifest, so a fresh Conan cache may need network access.
Use `cargo test -- --include-ignored` to also run the focused integration
tests that require additional tools.

Run `cargo +nightly miri test` to check the unit tests that work with
Miri's default isolation. Keep using native `cargo test` for the
filesystem and database tests and for the CLI suite, which starts external
programs.

## ARM64 Linux in QEMU

Install Clang, an ARM64 Linux GCC toolchain and sysroot, and QEMU user-mode
tools. On Arch Linux the additional packages are `aarch64-linux-gnu-gcc`
and `qemu-user`. Try the standard-library-only [C++ example](examples/qemu-cpp):

```sh
cd examples/qemu-cpp
easypp doctor --target aarch64-linux-gnu
easypp build --target aarch64-linux-gnu
easypp run --target aarch64-linux-gnu
easypp test --target aarch64-linux-gnu
```

The default sysroot is `/usr/aarch64-linux-gnu`. Pass `--sysroot DIR` to
use another compatible ARM64 Linux SDK and runtime root. easypp uses that
root for target `pkg-config` metadata and passes it to QEMU as the guest
loader prefix. Native and ARM64 outputs and discovery databases are separate.
`easypp clean --target aarch64-linux-gnu` removes the selected target's
outputs. Debug cross builds use debug information with sanitizers disabled.

This profile is for hosted Linux C/C++ programs running under QEMU user mode.
It covers project libraries and SDK packages. Conan, CUDA, C++ modules, Qt/KDE
code generation, remote debugging, and cross-target CMake export remain
outside this profile.

## CUDA

With the NVIDIA CUDA Toolkit and its supported host compiler installed, put
`nvcc` on `PATH`. easypp compiles `.cu` files as CUDA C++20. They can be
executables, tests, or part of a library under `src/libs/`. An executable that
uses one of these libraries links the CUDA runtime automatically. C and C++
files still compile with Clang and retain their Debug sanitizers.

On the first CUDA build, easypp asks for an architecture. The suggested value
uses the first visible NVIDIA GPU's compute capability and the targets that
`nvcc` supports. A noninteractive build accepts the recommendation
automatically. When GPU detection is unavailable, the initial choice is nvcc's
default architecture. The project database remembers the choice across
profiles and `--no-cache` builds. See it with `easypp info`; CMake exports
carry over a selected architecture. `easypp clean` removes the saved choice.

Use `easypp cuda-arch sm_86` to change the saved target without cleaning.
`easypp cuda-arch default` restores nvcc's default, and `easypp cuda-arch`
offers the GPU-based recommendation in a terminal. The next build recompiles
the affected CUDA sources and relinks their targets.

CUDA kernels can call device functions defined in other `.cu` files in the
target or its static libraries. easypp runs device linking before host linking
and carries this setup into CMake exports.

The [CUDA smoke project](tests/fixtures/cuda) builds without a GPU. Its
`--gpu` argument launches a kernel and checks the result on a machine with
a working NVIDIA driver. The CUDA smoke test runs with `cargo test` when
`nvcc` is on `PATH`, and checks CMake export when CMake and Ninja are installed.

The [CUDA, GTK 4, and OpenMP Game of Life](examples/life-cuda) combines a GPU
simulation with a desktop interface and a headless CPU comparison.

## HPC module environments

Load the compiler and libraries in the shell that runs easypp. Native builds
honor `CC` and `CXX` as compiler executables. With neither set, easypp prefers
Clang and falls back to GCC. It reads `CPPFLAGS`, `CFLAGS`, `CXXFLAGS`,
`LDFLAGS`, and the active pkg-config paths. Keep the same module stack loaded
when running the program. Named C++ modules and header units require Clang.

On Aion, load `toolchain/gompi/2023b` and run `easypp run --release` from
`tests/fixtures/mpi-openmp` inside a Slurm allocation. The fixture uses the MPI
package exposed by the loaded stack and the selected compiler's OpenMP runtime.
When MPI is missing, easypp checks visible Lmod modules while keeping the
loaded toolchain active. A build reports competing MPI providers if it cannot
choose one from the current environment.

For CUDA projects in an Lmod environment, easypp looks for a visible CUDA
module when it finds `.cu` sources and `nvcc` is missing. Build and run from
the GPU allocation to use automatic GPU architecture detection. At ULHPC,
use an Iris GPU allocation for CUDA kernel execution.

The HPC examples cover communication and dependency setup.

- [Estimating pi](examples/hpc-pi) combines independent partial sums with an MPI reduction.
- [Heat diffusion](examples/hpc-stencil) exchanges boundary values between neighboring MPI ranks at every step.
- [Distributed Mandelbrot](examples/hpc-fractal) combines MPI, OpenMP, and CUDA to render and gather an image.
- [Spectral heat diffusion](examples/hpc-spectral) combines MPI, FFTW, HDF5, and xxHash and exercises Lmod and EasyBuild.

In a Slurm allocation, `easypp run` builds the selected
executable once on a compute task, then launches it in a separate step.
An executable that links MPI, including through an internal library, uses the
allocation's task count. Other executables use one task. OpenMP defaults to
the number of CPUs per task. easypp generates `run.slurm` on the first
successful build for a Slurm run and reuses it on later runs. Edit that file to
customize the application step.

To run from a Slurm login node, add a `[slurm]` section to `hpc.conf`. For
example, this requests one node and two tasks.

```toml
[slurm]
nodes = 1
tasks_per_node = 2
cpus_per_task = 2
time = "00:05:00"
```

`easypp run` requests those resources via `salloc` when no allocation is active.
Set `partition`, `qos`, `constraint`, or `gpus_per_node` if the site or program
needs them. An existing allocation supplies the task and CPU counts. Without
`[slurm]` or an active allocation, `easypp run` runs locally. Invoke easypp from
the allocation shell to let it manage the build and launch steps.

For unresolved headers and required build tools in an Lmod environment, easypp
looks for visible module families that can supply them. It checks headers with
the compiler and linker, and checks tools by running their version command.
It rejects candidates that would unload an active module. If more than one
module works, list your choice in `hpc.conf`. Installed EasyBuild modules in
`EASYBUILD_PREFIX/modules/all` are also available for discovery.

When no matching Lmod module is visible, easypp searches the configured
EasyBuild recipe index if `eb` is available. It provisions a unique recipe
for the active toolchain when the dry run has only that recipe to install.
Use an explicit recipe in `hpc.conf` to choose between versions or install
additional missing dependencies.

After a successful build that automatically loaded modules, easypp records
the modules and any EasyBuild recipes selected during discovery in `hpc.conf`. Keep the site's base
toolchain available when replaying the file. Edit the listed modules to
choose a different provider. easypp uses an existing file for builds and runs
and preserves your edits.

```toml
[lmod]
modules = ["mpi/OpenMPI/4.1.6-GCC-13.2.0", "system/CUDA/12.6.0"]

[easybuild]
recipes = []
```

For modules you want EasyBuild to provision, list the exact `.eb` recipe
filenames in `easybuild.recipes` and their resulting module names in
`lmod.modules`.
If the module stack cannot be loaded, easypp runs an EasyBuild dry run and
builds the recipes in `EASYBUILD_PREFIX` (default `~/.local/easybuild`).
EasyBuild must be available in the invoking environment.

For x86-64 Linux, the [EasyBuild recipe](packaging/easybuild/easypp-0.1.0.eb)
installs a prebuilt easypp and generates a module. This also works on clusters
whose Rust modules are too old to build easypp. Prepare the archive on a Linux
build machine with a recent Rust toolchain.

```sh
cargo rustc --release --locked --bin easypp -- -C target-feature=+crt-static
stage=$(mktemp -d)
install -Dm755 target/release/easypp "$stage/easypp-0.1.0/bin/easypp"
install -Dm644 LICENSE "$stage/easypp-0.1.0/share/licenses/easypp/LICENSE"
tar -czf easypp-0.1.0-linux-x86_64.tar.gz -C "$stage" easypp-0.1.0
rm -rf -- "$stage"
```

Copy the archive and the recipe to a shared cluster directory. In a compute
allocation, use the site's EasyBuild module to install into a user-owned prefix.

```sh
(
    module --force purge
    module load env/release/default tools/EasyBuild/5.1.1
    eb easypp-0.1.0.eb --sourcepath="$PWD" --prefix="$HOME/easypp-eb" \
        --module-naming-scheme=EasyBuildMNS --module-syntax=Lua
)
module use "$HOME/easypp-eb/modules/all"
module load easypp/0.1.0
```

## License

Easypp and its original examples are available under the [MIT License](LICENSE).
The kernel dice module also offers GPL-2.0-only as an alternative.

The imported examples retain their upstream licenses. See the notices for
[KMines](examples/kmines/LICENSES) and [VTE](examples/vte/COPYING.README).
