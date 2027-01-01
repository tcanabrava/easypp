# Building C and C++ projects

[Documentation index](README.md)

When a build command takes more than 10 seconds, easypp reports the tool,
the file it is producing, and the elapsed time. Compiler and linker
diagnostics stay grouped with the command that produced them.

## Why did it rebuild?

Run `easypp build --explain` to build normally and see the first reason
easypp found for rebuilding each stale output. For example, a newer header
names the input that triggered recompilation. A change to `CXXFLAGS` names
the variable without printing its value. Use `--verbose` to see full commands.

Up-to-date outputs produce no explanation. External tools that manage their
own builds may make additional decisions that easypp cannot report.

## How it works

- **Libraries**: every folder in `src/libs/` is a library made of its source
  files. Libraries are static by default. A folder with only headers produces
  no library file. C sources end in `.c`. C++ sources end in `.cpp`, `.cc`,
  `.cxx` or `.c++`. `.C` and the uppercase forms of those endings also mean C++.
  On Linux, use [`.cu` for CUDA](hpc.md#cuda) or [`.hip` for AMD HIP](hpc.md#amd-gpus).
- **Linking**: easypp reads the `#include`s. When `first_exec.cpp` includes
  `"static_lib1/lib1_header.hpp"`, it links `static_lib1`, plus whatever
  `static_lib1` includes from other libraries, in the right static-link order.
  Circular dependencies between libraries are reported as errors.
  Includes in blocks that are off on the target system are ignored, such as
  `#ifdef _WIN32` in a Linux build. The target comes from `--target`, or from
  the compiler that `CC` and `CXX` select. Other macros, such as `HAVE_HDF5`,
  can come from anywhere, so easypp still links the packages of those blocks.
  Declare them as [project options](#project-options) to link only what is selected.
  Easypp asks the compiler whether the current flags switch off includes
  for the HIP and CUDA runtimes, NCCL and pkg-config dependencies inferred from
  headers whose packages link the CUDA driver, runtime or cuBLAS. This
  also works through configuration headers and project `-I` directories.
  `export-cmake` and recipes check all packages this way.
  Blocks that depend on `__has_include` or `NDEBUG` always count.
  For macro-based includes, easypp asks the C or C++ compiler which project
  headers the macro selects. Probes across libraries share the build's job
  limit, as do probes across executables and tests. Later builds reuse results
  while the inputs are current. Use
  literal includes to discover external packages whose compiler flags are needed
  to find their headers.
- **Include paths**: only `src/libs` is on the include path, so a library's
  header is always written with its folder: `#include "static_lib1/lib1_header.hpp"`.
  Inside a library, its own headers can be included as `"lib1_header.hpp"`
  (quoted includes are found next to the including file). Writing a bare
  `"lib1_header.hpp"` elsewhere gets a warning naming the right form.
  If a public header relies on a local `-I` path, easypp checks one example
  per library from a client's perspective. When the client cannot find
  `<detail/val.hpp>`, for example, the warning suggests the installed
  spelling `<demo/detail/val.hpp>` for a library named `demo`.
  An angled include such as `<config.h>` also finds a header next to the
  source or at the top of its component, if no installed package has that
  header. A project's own `config.h` always comes before one from a package. Each
  `src/thirdparty/<x>/` folder (or its `include/` sub-folder, or its `src/`
  sub-folder when only that one holds headers) goes on with
  `-isystem`, so warnings from third-party code don't break the build. A
  third-party folder with `.c`/`.cpp` files (in it or its `src/`) is compiled
  into a library in the GNU dialect and linked into targets that include
  its headers. EasyPP skips programs defining `main()` and nested directories
  named `test`, `tests`, `example`, `examples`, `benchmark` or `benchmarks`.

  EasyPP follows third-party headers from the code that includes them.
  For example, including `<boost/multi/array.hpp>` uses the array library
  alone. A program that also includes `<boost/multi/adaptors/fftw.hpp>`
  picks up FFTW. Compiled third-party sources still contribute their own
  dependencies. If a header you use needs Qt's moc, Easypp generates and
  compiles its meta-object code in the third-party library. Project libraries
  under `src/libs` retain their full public interfaces, including headers
  that no program in the project uses yet.

### Flex and Bison

Put Flex `.l` and Bison `.y` files in a library or executable folder. With
`flex` and `bison` on PATH, easypp generates and compiles the C sources.
A grammar named `parser.y` produces `parser.tab.c` and `parser.tab.h`, so a
scanner in the same folder can include `"parser.tab.h"`. Give each generator
input of the same kind a distinct basename within the folder.

Flex scanners can use `%option noyywrap` or provide their own `yywrap`.
The [calculator example](https://github.com/tcanabrava/easypp-examples/tree/main/default/flex-bison/flex-bison/) shows both generators
working together in a library, with an executable and a test. It also works
with `easypp export-cmake`.

Use `.lpp` or `.ll` for C++ Flex scanners and `.ypp` or `.yy` for C++
Bison grammars. A C++ grammar named `parser.ypp` produces
`parser.tab.cpp` and `parser.tab.hpp`. Each C++ parser has its own output
directory for Bison's supporting headers. CMake export supports the C
and C++ grammar layouts and regenerates missing Bison headers.

### Protocol Buffers and gRPC

Put `.proto` files in the folder for the program or library that owns them.
Paths in `import` statements and generated `#include` directives are relative
to that folder. If all of the component's schemas are under `proto/`, use that
subfolder as the root. For example, `proto/api/forecast.proto` then generates
`api/forecast.pb.h` and can import `shared/reading.proto` from the same root.

- Include `api/forecast.pb.h` for C++. Install `protoc` and the `protobuf`
  development package.
- Include `api/forecast.pb-c.h` for C. Install `protoc`, the `protoc-gen-c`
  plugin, and the `libprotobuf-c` development package.
- Include `api/forecast.grpc.pb.h` to generate C++ client and server stubs
  alongside the message classes. Install `grpc_cpp_plugin` and the `grpc++`
  development package in addition to Protobuf.

You can keep schemas for checked-in bindings in the component. Easypp starts
generation when a matching include still needs a header. Changes to imported
schemas trigger regeneration. Libraries can expose bindings through a regular
public header. Native builds and CMake exports both support generation and
install the generated headers and runtime dependency metadata.

Start from an example with `easypp new --example default/protobuf/weather-report`.
The [weather report](https://github.com/tcanabrava/easypp-examples/tree/main/default/protobuf/weather-report)
uses C++, the [sensor log](https://github.com/tcanabrava/easypp-examples/tree/main/default/protobuf/sensor-log)
uses C, and the [thermostat](https://github.com/tcanabrava/easypp-examples/tree/main/networking/grpc/thermostat)
has a gRPC server and client.

### SOAP bindings

Put a local WSDL and its schemas in the folder for the program or library
that uses the binding. Easypp looks for generated headers requested by that
component:

- `#include "wsdl_weather.h"` selects KD SOAP and matches `weather.wsdl`.
  Install KD SOAP for Qt 6. Easypp runs `kdwsdl2cpp` and Qt moc.
- `#include "soapH.h"`, `"soapStub.h"`, or a header such as
  `"soapWeatherBindingProxy.h"` selects gSOAP when there is one matching
  WSDL. Install the gSOAP development tools and runtime. A C-only component
  gets the C client API. C++ components can also request generated proxy
  classes. Include the generated `.nsmap` for the WSDL binding in one source
  file. The gSOAP runtime does not link without its namespace table.

Use an explicit mapping in `easypp.conf` when the header has a custom name
or the component contains several WSDLs. Paths are relative to the project root.

```toml
[[soap]]
wsdl = "src/libs/weather/weather.wsdl"
backend = "kdsoap"
header = "weather.h"
```

Set `backend = "gsoap"` for a gSOAP client. A custom gSOAP header forwards to
`soapH.h`. Add `component = "src/bin/weather.cpp"` for a single-file target,
or name the target's folder when its WSDL lives elsewhere. Each component
can select its own backend. gSOAP supports one client binding per component.
It uses the standard gSOAP C or C++ runtime.

Changes to imported local schemas trigger regeneration. Native builds and
CMake exports generate the bindings in their build directories.

### Project-specific generators

Put a Python script at `easypp/generate.py` when the project needs a custom
generation step. Python 3 is required for projects with this script. Build,
run, debug, test, install, lint, and watch can execute the hook with your
user permissions. When a program and a test share a name, `easypp debug NAME`
prefers the program even if all its sources are generated. Excluding that
program in `easypp.conf` lets the debugger select the test.

For one output per input, use the built-in `@generate` decorator. Easypp
provides the Python module when it runs the script, including in exported
CMake builds. No Python package installation is needed for the decorator.

```python
import subprocess
from easypp import generate

@generate("src/firmware/gba/*.png", "spritesheet_{stem}.inc")
def spritesheet(source, output):
    subprocess.run(["img2bytes", source, output], check=True)
```

Each matching file creates an independent job. For example, `bg.png`
produces `spritesheet_bg.inc`. The function receives two `pathlib.Path`
objects, a project-relative source and an absolute output. Easypp creates
the output directory, tracks additions and removals, and rebuilds only
the affected jobs when inputs change.

Use a fixed project subdirectory with wildcards in the filename only.
By default the input directory is the component. For assets elsewhere,
supply `component=` explicitly, for example
`@generate("data/*.png", "{stem}.inc", component="src/bin/demo")`.
Give each decorated function a distinct name. Keep top-level code free
of side effects because the script loads during planning and for each job.

The script can read the [options of the project](#project-options). A switch is
`True` or `False`, and a choice is its name:

```python
from easypp import generate, options

if options["ui"] == "gtk":
    @generate("src/libs/ui_gtk/*.png", "{stem}.inc")
    def icon(source, output):
        subprocess.run(["img2bytes", source, output], check=True)
```

Use this to leave out jobs whose tools another selection does not need. Easypp plans
and runs the jobs again when an option changes. A CMake export keeps the options that
it was written with. Scripts that use the manual protocol can import `options` too.

#### Manual generator protocol

For multiple inputs or outputs per job, or dependencies between jobs,
use the existing protocol instead of decorators. Easypp calls the script
with two forms:

```text
generate.py plan
generate.py generate JOB OUTPUT_DIR EASYPP
```

`plan` prints a JSON array to standard output. For example, a job that turns
a template into a header for the program in `src/bin/demo/` declares:

```json
[
  {
    "name": "messages",
    "component": "src/bin/demo",
    "inputs": ["data/messages.txt", "easypp/messages.py"],
    "outputs": ["messages.h"]
  }
]
```

Use an existing component path. For [firmware and kernel modules](platforms.md),
use `src/firmware/<board>`, `src/kernel-module/<name>.c`, or
`src/kernel-module/<name>`. A mixed build plans the jobs once before
compiling any target. Selecting a board runs jobs for that board and
project libraries. A user-space build such as `easypp build --binaries`
skips board and kernel jobs.
When [source exclusions](#source-selection-and-compiler-flags) match an
entire component, Easypp still reads the generator plan but skips that
component's jobs. Re-export CMake after changing the selected components.

Paths in `inputs` are relative to the project root. `outputs` and optional
`generated_inputs` are relative to the component's generated directory.
Use `generated_inputs` to depend on outputs from another job in the same
component. Give jobs unique names and each output a single producer. Keep
`plan` side-effect-free and print any diagnostics to standard error.

To reuse a plan between builds, return a JSON object with `jobs` (the same
array) and `plan_inputs` (project-relative paths). List every file read to
decide which jobs and outputs exist, plus every directory searched for new
entries. A directory tracks changes to its direct entries. List nested
directories and any files whose contents affect the plan separately. Easypp
also checks the script, Python executable, and environment. Job `inputs`
still decide when to run each job. `--no-cache` always asks for a fresh plan.

The script runs from the project root. On `generate`, it writes the job's
declared files to the absolute `OUTPUT_DIR` under the current build profile.
The `EASYPP` argument is the absolute path to the running Easypp executable.
A hook can use it to build a host tool in a separate Easypp project and then
use that tool during generation. The parent build holds the project lock
while the hook runs. Easypp reports a recursive command if a hook tries to
build or clean that same project.

Easypp orders the jobs, runs independent jobs in parallel, and reruns jobs
when their declarations, scripts, or inputs change or an output is missing.
The component can include generated headers and compile generated C and C++
sources, which can include headers from the top of the component by name. A generated `.qrc` goes through `rcc`, which also tracks the assets
it references. `easypp info` and `easypp info --check` inspect the source tree
without running the hook. CMake export runs the hook to discover generated
sources and records the jobs it found. CMake checks the plan at configure time
and reconfigures when tracked plan inputs change. The exported build runs the
jobs with Python 3 and writes their outputs under its own build directory.
Re-export when the job declarations or the generated source dependencies change. If a
hook uses its `EASYPP` argument, CMake looks for `easypp` on `PATH` or uses the
path set in `EASYPP_EXECUTABLE`. It passes an empty argument when Easypp is absent.
Frozen builds and tests reject projects with a hook before invoking
Python because the frozen report cannot verify custom generation.
`easypp info` skips the hook and reports only targets visible in the source tree.
`easypp test --list` asks the hook for its plan so it can list generated tests
without running generation jobs.

### Generators from libraries

An installed library can bring a generator for its own file types. Name its
pkg-config package in `easypp.conf`, before the first `[section]`:

```toml
generators = ["mylang"]
```

Easypp then generates code from the matching files in your libraries, programs
and tests. Sources can include the generated headers by name, and the headers of a
library are installed with it. `easypp info` lists the files. A library of the project
or a source dependency can have the same line in its own `easypp.conf`. A program
still needs at least one C or C++ source of its own. Give the inputs of a
component distinct names, because their outputs share a folder.

Without this line easypp ignores the generator. Cross builds do not support these
generators yet. CMake exports find the generator again through pkg-config.

#### Shipping a generator with your library

Set `easypp_generator` in the library's `.pc` file to the absolute path of a
[Lua](https://www.lua.org/manual/5.4/) script. Easypp contains Lua, so your users
do not need to install it. The
[States and Player examples](https://github.com/tcanabrava/easypp-examples/tree/main/desktop/generators)
are such a library and a project that uses it.

```text
prefix=/usr
bindir=${prefix}/bin
easypp_generator=${prefix}/share/mylang/easypp.lua
```

The script describes the command for each file. Easypp runs the command later, and
only when the output is out of date:

```lua
generator {
  name = "mylangc",
  files = "*.mylang",
  outputs = { "{stem}.mylang.h", "{stem}.mylang.cpp" },
  depfile = "{stem}.d",
  packages = { "mylang" },
  command = { "{bindir}/mylangc", "{input}", "-H", "{output1}", "-o", "{output2}", "-MF", "{depfile}" },
}
```

| Field | Meaning |
| --- | --- |
| `files` | One filename pattern or a list. Folders are not part of the pattern. |
| `outputs` | Files the command writes. Easypp compiles C and C++ sources among them. |
| `command` | The program and its arguments, without a shell. |
| `name` | What easypp shows while generating. The default is the package name. |
| `packages` | pkg-config packages that the generated code uses. |
| `depfile` | A Make-style list of the other files that the command read. Without it, easypp only watches the input itself. |
| `language` | `"c"` or `"c++"`, when the files contain code that ends up in the output. [Compile rules](#source-selection-and-compiler-flags) for the file then apply to the generated sources, which can also include headers next to it. |
| `flags` | Compiler flags for the generated sources. Without them, easypp turns off their warnings. |
| `describe` | A function for commands that depend on the file. |

`files`, `outputs` and `command` are required. `command` can use these placeholders:

- `{input}`, `{output1}`, `{output2}` and so on, `{depfile}`, and the folders `{input_dir}`
  and `{output_dir}`
- `{name}` and `{stem}`, the filename with and without its last extension. `outputs`
  and `depfile` accept these two as well.
- every variable of the `.pc` file, such as `{bindir}`. Prefer them to fixed paths, so
  that CMake exports work on other machines.

Write `{{` and `}}` for plain braces. A program without a folder, such as `"flex"`, is
looked up on `PATH`. Do not rely on the current folder, which differs in CMake exports.

`describe` receives a table with `name`, `stem`, `folder` (inside the project) and
`read()`, which returns the contents of a UTF-8 file. The fields it returns replace those
of the declaration, except `files`, `language` and `flags`, which it cannot return. If
those differ between files, declare one generator for each kind of file. Return `nil` to
skip the file:

```lua
generator {
  files = "*.mylang",
  packages = { "mylang" },
  describe = function(file)
    if file.read():match("^#fragment") then return nil end
    return {
      outputs = { "{stem}.cpp" },
      command = { "{bindir}/mylangc", "{input}", "-o", "{output1}" },
    }
  end,
}
```

A script can declare several generators. It has Lua's `string` and `table` libraries but
cannot open other files or start programs. For a longer example, see
[easypp's own script for Flex and Bison](../assets/generators/grammar.lua). Easypp's scripts
also use fields that libraries cannot. Build reports record the script and its programs,
so `--frozen` detects when either changes.

### Gettext

Put gettext catalogs in `po/<locale>/<domain>.po` and install the gettext
tools to make `msgfmt` available. Easypp compiles catalogs to the standard
`locale/<locale>/LC_MESSAGES/<domain>.mo` layout. It adds the generated data
directory to `XDG_DATA_DIRS` for programs and tests and installs the catalogs
under `share/locale`. CMake exports build the catalogs in the build directory's
`share/locale`, expose them to CTest through `XDG_DATA_DIRS`, and install them
to `CMAKE_INSTALL_LOCALEDIR`. Projects that use plain libintl can pass the
generated locale directory to `bindtextdomain`.

### C++ modules and header units

- **C++ named modules**: put interfaces and partitions (for example, `.cppm`
  files) next to the other sources in a library or multi-file executable.
  `import name;` discovers the provider and links its library. Clang builds
  compiled module interfaces before their importers. Each importer can start
  once its own interfaces and header units are ready. Interface changes
  invalidate dependent objects. See the [modules example](https://github.com/tcanabrava/easypp-examples/tree/main/default/cpp/modules/README.md).
  When source declarations identify a named-module project, easypp also uses
  `clang-scan-deps` if installed to discover imports in included headers and
  select imports from the active preprocessor branches. It falls back to
  source-text discovery for units Clang cannot scan before generation.
  Changing the Clang executable invalidates cached compiled interfaces.
  Named modules supplied by external packages are outside the current support.
- **Standard library modules**: `import std;` and `import std.compat;` use the
  module sources supplied by Clang's selected C++ standard library. Easypp
  discovers them from its installed JSON manifest and compiles only the
  modules a build needs. See the [standard modules example](https://github.com/tcanabrava/easypp-examples/tree/main/default/cpp/std-module/README.md).
  CMake export for these imports requires CMake 4.5 or newer and Ninja.
- **C++ header units**: `import "header.hpp";` and `import <array>;` compile the
  header as a Clang PCM. The same discovery rules used for includes determine
  library dependencies. Changes to the imported header or its textual includes
  rebuild the unit. See the [header units example](https://github.com/tcanabrava/easypp-examples/tree/main/default/cpp/header-units/README.md).
  Imports must be written directly in C++ source files. CMake export cannot
  export projects that use header units.

### Dependency visibility

Easypp infers the scope of each library dependency from the files that use it.
Run `easypp info --explain` to see the scope and a representative source file.

| Where a dependency is used | CMake scope | Who gets its compile requirements |
| --- | --- | --- |
| Public header or module interface of a compiled library | `PUBLIC` | Library and consumers |
| Only implementation files or headers under `src/libs/<name>/private/` | `PRIVATE` | Library itself |
| Header-only library | `INTERFACE` | Consumers |

For example, if `render.hpp` includes `game/game.hpp` and only `render.cpp`
includes `pixelfont/pixelfont.hpp`, a consumer of `render` inherits the
compile requirements of `game`. The compile requirements of `pixelfont`
stay with `render`. If both files include a dependency, the public use wins.

Recognized headers and template fragments in a project library count as
public unless they are under its top-level `private/` directory or match
[source exclusions](#source-selection-and-compiler-flags). If a public
header uses a macro include or names a private or excluded header, Easypp
asks the compiler to preprocess it as a consumer. This catches dependencies
on omitted headers while allowing an implementation-only include guarded by
`#ifdef render_EXPORTS`. An implementation-only macro does not change the
scope of unrelated dependencies. Vendored libraries keep their layout.
If `easypp/generate.py` produces only implementation sources for a library,
their dependencies follow the same visibility rules as handwritten sources.
Generated interfaces and headers that cannot be probed independently can
still require conservative propagation.

Some compiler options affect the binary interface even when only the
implementation uses the SDK. Easypp forwards package settings for enum size
(`-fshort-enums`), `wchar_t` size (`-fshort-wchar`), structure packing
(`-fpack-struct`, including values 1, 2, 4, 8 and 16), their negative forms
and `-D_GLIBCXX_USE_CXX11_ABI=0` or `=1`. It reports conflicts between these
requirements and explicit compiler, environment or per-source options,
including options in nested compiler response files.
If a package selects a libstdc++ ABI, undefining its macro with `-U` also
counts as a conflict. Easypp checks both `-DNAME` and `-D NAME` spellings,
including arguments forwarded through `-Wp,`, `-Xpreprocessor` and `-Xclang`.
In pkg-config declarations, `-D_GLIBCXX_USE_CXX11_ABI` means the same
as `-D_GLIBCXX_USE_CXX11_ABI=1`. Use the literal value `0` or `1` for an
explicit definition. Easypp rejects other spellings in SDK declarations
and in overrides of a required ABI because it cannot safely evaluate
preprocessor expressions for every consumer. When a private SDK groups several
definitions in one `-Wp,` argument, only the ABI requirement reaches clients.
For SDK response files, prefer an absolute path such as
`@${pcfiledir}/abi.rsp` in the `.pc` file. Relative paths depend on the
client's build directory. Generated CMake checks follow nested response
files and rerun configuration when those files change.
Keep other ABI settings consistent across the project and its consumers.
Easypp cannot verify the settings used to build a precompiled binary.

When CMake looks up a pkg-config dependency, Easypp's generated CMake
files compare the full set of recognized ABI flags against the set recorded
at export or install time. Adding a flag, removing one or appending a
conflicting option fails configuration. Reordering the same flags is safe.
Two SDKs can have the same version and disagree
on enum size. This check also applies to a static library's private link
dependencies. A shared library's private SDK stays out of the installed
CMake interface.

After changing `PKG_CONFIG_PATH`, run `cmake --fresh -S . -B build-cmake`
to repeat package discovery in an existing CMake build directory. Native
Easypp builds pick up the changed search order automatically. Use
`easypp build --report` to see the selected package file and compile flags,
or `--frozen` with a previous report to reject a change of SDK.

A static archive can still need its private libraries at the final link.
Easypp keeps those link arguments in native builds, CMake and the installed
pkg-config file. Shared libraries link their private dependencies themselves.
On Linux and macOS, `--linkage shared` adds `-fPIC` to library compilation. Individual
dependencies such as Qt can independently require position-independent code.

Static `.pc` files retain concrete link flags for compatibility. For unpinned
pkg-config providers with custom library paths and only `-I` compile flags,
Easypp also writes `Requires.internal`. With pkgconf 3.0.11, updating
`PKG_CONFIG_PATH` then allows a moved SDK to be found when the old path is
gone. A `--static` query can also return those include paths. Implementations
that ignore this extension, and SDKs with private definitions or other
compiler options, rely on the original link paths. The installed CMake
package looks up pkg-config dependencies when configuring the client.

### System dependencies

If another build installs dependencies with `.pc` files, put its install
prefix at the top of `easypp.conf`, before any tables.

```toml
pkg_config_prefix = "build_prefix"
```

Relative paths start at the project root. For native builds, easypp searches
`lib/pkgconfig`, `lib64/pkgconfig` and `share/pkgconfig` under that prefix
after managed packages and before the shell's `PKG_CONFIG_PATH`. This lets a
local package require libraries from loaded modules. EasyPP also looks for
installed CMake targets in `lib/cmake` and `lib64/cmake` under the prefix,
without replacing the shell's library search paths. Leave the setting out
when pkg-config already finds your dependencies. Cross builds keep using
their target's search paths.

- **System libraries** (Linux): `#include` a system header and easypp
  links the library that provides it. The compiler's standard `<assert.h>`
  needs no extra library. Use `<libassert/assert.hpp>` for libassert.
  For ordinary library headers, easypp checks these rules in order:
  1. A pkg-config package named like the header: `<SDL2/SDL.h>` → `sdl2`,
     `<curl/curl.h>` → `libcurl`, `<GLFW/glfw3.h>` → `glfw3`, `<zlib.h>` → `zlib`.
     Folder, file name and symbolic links all count: `<event2/event.h>` →
     `libevent`, `<gif_lib.h>` → `gif`. A [table of workarounds](header-providers.md)
     covers common headers with unrelated names, such as `<jpeglib.h>` →
     `libjpeg` and `<unicode/unistr.h>` → `icu-i18n`.
  2. A package whose own include folder holds the header: `<SDL.h>` is in
     `/usr/include/SDL2`, `<gtk/gtk.h>` in `/usr/include/gtk-4.0`. If several
     packages match, it prefers the most specific path and newest-looking
     version. For equally ranked paths it prefers a package matching the
     header or its first directory, allowing a `lib` prefix on either side
     (for example, `<xc.h>` and `libxc.pc`), then one with fewer include paths
     and a shorter name. Packages can share one include folder, as GLib and
     GIO or the parts of GStreamer do. Easypp compares the names in a
     C header with those that the libraries of these packages export:
     `<gio/gio.h>` → `gio-2.0`.
  3. A `lib<name>.so`/`.a` in the `-L` directories from `LDFLAGS`,
     `LIBRARY_PATH`, the compiler's library folders or `/usr/local/lib`,
     `/usr/lib64`, ...: `<pthread.h>` → `-lpthread`. For `<prefix/module...>`
     it tries `lib<prefix>_<module>` first, which covers compiled Boost
     libraries: `<boost/json.hpp>` → `-lboost_json`. Libraries outside the
     linker's default folders get `-L` and an rpath. So do the shared
     libraries of pkg-config packages in such folders, for example in a
     prefix added with `PKG_CONFIG_PATH`. `LD_LIBRARY_PATH` still wins.
  4. For a header that nothing above provides, the target of an installed
     [CMake package](#libraries-that-only-ship-a-cmake-package) whose own include
     folder holds it: `<qmobipocket/mobipocket.h>` → `QMobipocket6`.
  5. A header that comes with a MinGW-w64 compiler: the import library that
     exports most of the functions in the header, unless the compiler links it
     anyway: `<winsock2.h>` → `-lws2_32`, `<wingdi.h>` → `-lgdi32`,
     `<mmsystem.h>` → `-lwinmm`. `<windows.h>` includes the headers of many
     libraries and adds none, so also include the header of the library you use.
  6. `<math.h>` → `-lm`. On systems with glibc older than 2.34, `<dlfcn.h>`,
     thread headers such as `<pthread.h>`, and `<sys/mman.h>`, `<aio.h>` and
     `<mqueue.h>` also add `-ldl`, `-lpthread` or `-lrt`.
  7. OpenMP: `<omp.h>` or any `#pragma omp` line adds `-fopenmp` to compiling
     and linking.

  Header-only libraries (`<nlohmann/json.hpp>`) link nothing. The flags come
  from `pkg-config`, which also follows `Requires:`. Without `pkg-config` they
  are read from the `.pc` file. Easypp finds package headers through both
  `-I` and `-isystem`, whether the path follows a space or is part of the
  same argument. Package `-I` flags become `-isystem` when compiling. Each
  library or executable inherits compile flags through the
  [public dependencies](#dependency-visibility) of the libraries it uses. System libraries are linked with
  `-Wl,--as-needed`, so an unnecessary guess is dropped by the linker.
  `easypp info` shows what was picked.

  For a compiler-visible header such as `<vendor/json.hpp>` or
  `<vendor/json/value.hpp>`, Easypp tries the qualified component
  `vendor_json` and the package name `vendor`. A filename alone cannot
  select an unrelated `json.pc` or `libjson`. A package can still supply a
  header through its own include directory. Use `easypp info --explain`
  to inspect the selected provider.

  For SDKs with headers in `<prefix>/include`, Easypp looks for matching
  package configs under `lib/cmake`, `lib64/cmake`, the toolchain's multiarch
  library directories and `share/cmake`. For example, `VendorConfig.cmake`
  in `lib/cmake/Vendor-2.0` suggests the CMake target `Vendor::json`.
  Generated CMake projects and installed packages use the target if it
  exists and fall back to the inferred library or headers otherwise.
  Explicit pkg-config providers and libraries outside the linker search
  path keep their original selection. Native builds do not run CMake.

  On Linux, Easypp links nothing for a header the compiler finds by itself when the
  libraries of its package contain their own startup code (`_start`). Those libraries
  are for standalone tools. For example, `<valgrind/memcheck.h>` needs no library.

  On fresh and cached native builds, Easypp checks whether the linked
  executable uses the shared library supplied by the SDK next to the
  selected headers. For example, if the SDK supplies `libvendor_json.so.8`
  and the executable needs `libvendor_json.so.7`, the build stops. Check
  the include and library search paths for conflicting installations.

  | Host | Names compared | Example |
  |---|---|---|
  | Linux | ELF dependency and library SONAME | `libvendor_json.so.7` |
  | macOS | Mach-O load command and dylib install name, ignoring directory changes | `libvendor_json.7.dylib` |
  | Windows | PE import and the DLL name in the SDK's import library or DLL, ignoring case | `vendor_json-7.dll` |

  Easypp reads these names without loading the libraries. It skips the
  comparison for static archives, missing or ambiguous SDK libraries and
  names without a recognizable version. The check covers inferred external
  dependencies. For project libraries, see [Shared libraries](#shared-libraries).

  If an inferred provider links a library with the same linker name as a
  library in the checkout, Easypp asks for a checkout header. For example,
  `#include "codec/codec.h"` selects the library under `src/libs/codec`.
  Set `EASYPP_HEADER_PROVIDERS` for the header if you intend to use an
  installed pkg-config provider.

  If several installed packages provide a header, set
  `EASYPP_HEADER_PROVIDERS` to a JSON object mapping the header spelling to
  the exact pkg-config package or CMake target. For example, on a machine that has both the GTK 3
  and GTK 4 development packages:

  ```sh
  EASYPP_HEADER_PROVIDERS='{"gtk/gtk.h":"gtk+-3.0"}' easypp build
  ```

  The selected package must expose the header through its compiler include
  flags, or the header must be in a folder the compiler already searches, such
  as `/usr/include`. This also helps when Easypp finds no library for a header
  installed there. Easypp reports an error if a used pin names a missing package or
  header. If `pkg-config` is installed and cannot resolve the pinned package's
  flags, for example because a dependency in `Requires` is missing, Easypp
  stops before compiling or running the program. Use the same variable with
  `easypp info --explain` to see the choice and with `--frozen` to reproduce
  a recorded build.

#### Libraries that only ship a CMake package

Some libraries install `lib/cmake/<name>/*Targets.cmake` files but no pkg-config
file. Easypp reads the include folders, definitions, options and libraries of
their targets from these files. It never runs CMake for this.

* For a package outside the default library folders, set `CMAKE_PREFIX_PATH` as you
  would for CMake, or add `-L/path/to/prefix/lib` to `LDFLAGS`.
* Several targets of a package can share an include folder. Easypp takes the one
  named like the header or the package, or the one that links all the others.
  Otherwise the error message lists them, and `EASYPP_HEADER_PROVIDERS` chooses
  one: `{"shared.h":"Kit::extra"}`.
* A definition for one language, as in Kokkos, applies to all your files. A
  target that needs `OpenMP::OpenMP_CXX` or `OpenMP::OpenMP_C` adds `-fopenmp`.
* Properties that depend on other conditions need CMake itself. The error
  message names such a target, or the dependency that easypp could not find.
  Pass its flags with `CPPFLAGS` and `LDFLAGS`.

`easypp export-cmake` finds these packages with `find_package`.

### Toolchain and development commands

- **Compilers**: `.c` files use C23, passed as `-std=c2x` so that GCC 13
  accepts it too. C++ files use C++23, passed as `-std=c++2b` for Clang 16 and
  Intel's 2023 compilers, and executables containing C++ link
  through the C++ driver. easypp honors `CC` and `CXX`, prefers Clang by default,
  and falls back to GCC. The warning flags are `-Wall -Wextra -pedantic -Werror`.
- **Moving on to CMake**. `easypp export-cmake` writes a root `CMakeLists.txt`
  for project settings and dependency discovery, and defines each target in
  the `CMakeLists.txt` in its source folder. Single-file programs and tests
  are defined together in `src/bin` and `src/tests`, respectively. The export
  preserves link and include paths, warning flags, and CTest settings, and
  puts shared sanitizer logic in `cmake/EasyppSanitizers.cmake` when needed.
  Both builds allow long string literals in generated C files, for example
  when a generator embeds a data file. This exception is local to generated C.
  CMake requires distinct target names and reserves names such as `test` and
  `install`. When a name clashes, a test's target ends in `_test`, a program's in
  `_program` and a library's in `_lib`. CTest and the installed files keep the
  original names.
  Use `--force` to replace existing files at the generated paths.
  Exported projects track symlinks in GLib assets, Qt shader includes and
  Protobuf schema paths. Redirecting a link can select an older file, so
  the build also watches the directory containing the link. Adding or
  removing a sibling file there can trigger an extra generation step.
  Build the export and run `cmake --install build-cmake --prefix /path/to/prefix`
  to install its programs, libraries, headers, and development metadata.
- **Formatting and linting** cover `src/bin`, `src/libs`, `src/tests`,
  `src/firmware/<board>` and `src/kernel-module`. Source discovery skips
  hidden entries, symlinks, `src/thirdparty` and paths matched by
  [source exclusions](#source-selection-and-compiler-flags). `easypp fmt` formats sources
  and headers with four spaces, braces on every body and a 120-column limit.
  `easypp lint` runs clang-tidy on C and C++ sources and checks included
  project headers. It skips HIP and CUDA sources, including C++ files selected
  by `cuda_sources`. Warnings in excluded headers are filtered out, but
  compiler errors in those headers still fail lint when a source includes them.
  For MXE targets, lint checks only C sources and warns about the C++ sources
  that it skips, because clang-tidy cannot find the C++ headers of MXE's GCC.
  Firmware uses the board's target and compiler flags. For kernel
  modules, lint checks C sources and uses native Linux kernel headers when
  available. It does not run Kbuild or reproduce all its compiler options.
  `easypp new` writes `.clang-format` and `.clang-tidy`. Existing project
  settings take precedence. If an older `HeaderFilterRegex` lists only
  `libs|bin|tests`, add `firmware|kernel-module` to include those headers.

### C and C++ API documentation

Run `easypp doc` from a project with `doxygen` on `PATH` and open
`build/doc/html/index.html`. To browse declarations by source file, open
`build/doc/html/files.html`. For example, put this in `src/libs/money/money.hpp`.

```cpp
/// Return the total for all purchases, in cents.
int total(int price);
```

The default extracts documented and undocumented declarations from
`src/bin`, `src/libs`, `src/tests`, `src/firmware` and `src/kernel-module`.
It respects the project's [source exclusions](#source-selection-and-compiler-flags),
skips hidden files and directories, symlinks and `src/thirdparty`, and writes
`build/doc/xml`. A symlink at `src` itself stops generation. An explicit
Doxyfile, MrDocs or QDoc configuration controls its own inputs.

The default parses HIP (`.hip`), CUDA (`.cu` and `.cuh`) and include fragments
(`.inc`, `.inl`, `.ipp`, `.tcc` and `.tpp`) as C++. No compiler or dependency
installation is required.

#### Test documentation

Use `easypp doc --tests` to document `src/tests` with Doxygen. This includes
private members such as Qt Test slots, file-local `static` functions and
functions in anonymous C++ namespaces. Put a documentation comment above
each case to describe the behavior it checks.

```cpp
private slots:
    /// An empty cart costs nothing.
    void emptyCart() { QCOMPARE(total(0), 0); }
```

Open `build/doc-tests/html/index.html` or read the XML in `build/doc-tests/xml`.
This command keeps `build/doc` intact and does not compile or run tests.
Use `easypp test` to run them. The `--tests` option uses the built-in
Doxygen configuration and cannot be combined with `--config`.

#### Project documentation settings

Pass `--config FILE` to use a project's own settings. The filename selects
the generator. Keep source files and configuration outside `build/doc`, which
Easypp replaces when generation succeeds. Only use configurations you trust.
Sphinx runs Python code and Doxygen configurations can specify external commands.

| Command | Behavior |
| --- | --- |
| `easypp doc --config Doxyfile` | Run Doxygen from the project root using the specified [configuration](https://www.doxygen.nl/manual/config.html). Easypp sets the HTML and XML output paths. |
| `easypp doc --config docs/mrdocs.yml` | Run [MrDocs](#mrdocs) for a C++ HTML reference. The filename `mrdocs.yaml` also works. |
| `easypp doc --config docs/project.qdocconf` | Run [QDoc](https://doc.qt.io/qt-6/qdoc-index.html) with the project's source paths and HTML settings. Put `qdoc6` or `qdoc` on `PATH`. |
| `easypp doc --config docs/conf.py` | Generate Doxygen XML and run `sphinx-build` with the configuration directory as the source directory. |

Easypp enables QDoc's warning limit and defaults it to zero. A missing code
example or broken reference can otherwise produce incomplete pages. To allow
a known number of warnings, set `warninglimit` in the project's `.qdocconf`.

For a Sphinx manual, install [Breathe](https://breathe.readthedocs.io/en/latest/quickstart.html)
in the same Python environment as Sphinx. Save this in `docs/conf.py`.

```python
import os

project = "Checkout"
extensions = ["breathe"]
breathe_projects = {"checkout": os.environ["EASYPP_DOXYGEN_XML"]}
breathe_default_project = "checkout"
```

Use the function name from the header in `docs/index.rst`.

```rst
Checkout
========

.. doxygenfunction:: total
```

Run `easypp doc --config docs/conf.py`. Easypp gives Sphinx the path to
the new XML for this run. Easypp passes `-W` to Sphinx so warnings, including
a Breathe reference to a renamed or missing function, fail the build. Fix the
reference or configure intentional warning suppressions in `conf.py`.

Each successful invocation replaces only the selected site. Easypp keeps the
previous HTML and XML if the generator fails, the Doxygen index is empty,
or the output directory contains no nonempty HTML files.
`easypp clean` removes both sites.

#### MrDocs

Put [MrDocs](https://github.com/cppalliance/mrdocs/releases/tag/2026.11.10)
on `PATH`. To document headers such as `money.hpp` above without a build,
save these settings in `docs/mrdocs.yml`.

```yaml
source-root: ..
input: [../src/libs]
```

Run `easypp doc --config docs/mrdocs.yml` and open `build/doc/html/index.html`.
With `multipage: false`, open `build/doc/html/reference.html` instead.
MrDocs resolves paths relative to its configuration file. Set `extract-all: true`
to include undocumented declarations.

If headers need the project's include paths or compiler definitions, run
`easypp build` first and add this line to the same file.

```yaml
compilation-database: ../compile_commands.json
```

This mode sees headers included by the translation units in the database.
Refresh the database after changing build settings. Easypp passes your
configuration directly to MrDocs, forces HTML into a temporary directory,
and rejects empty results and extraction errors before replacing the site.
Use trusted configurations only. MrDocs can run CMake if configured with a
`CMakeLists.txt` as its compilation database.

### Project catalog

`easypp new --list` lists projects from the
[example catalog](https://github.com/tcanabrava/easypp-examples). Project
identifiers have three parts, such as `desktop/qt/qt-tasks`. Run
`easypp new --example desktop/qt/qt-tasks` to create `./qt-tasks`, or
append a directory name to choose a different destination. For firmware,
kernel modules, projects with `easypp.conf` and examples without `src/bin`,
`easypp new` points to the project's `README.md` when available. Check it
for required boards, toolchains and runtime dependencies.

`easypp new my-project` uses the embedded starter offline. Use `easypp new .`
in an existing directory without `src/`. Existing editor settings are preserved.

The binary includes the Git commit ID from [catalog.rev](../catalog.rev).
Both catalog commands fetch that revision of the official catalog. If the
revision is unavailable, the command fails without switching to a newer one.

Administrators can select a Git mirror in `%ProgramData%\easypp\easypp.conf`
on Windows or `/usr/etc/easypp.conf` on Unix. Both `new --list` and
`new --example` use these machine-wide settings. Custom
mirrors use their default branch unless `revision` specifies a full 40-digit
commit ID.

```toml
[templates]
mirror = "https://example.org/course/examples.git"
# revision = "..."  # Replace with the full commit ID from this mirror.
```

The catalog can contain regular files, including binary assets. A filename
ending in `.tera` is rendered as UTF-8 with Tera and written without that
suffix. The template context supplies `project_name`, `clang_format`, and
`clang_tidy`.

### Source selection and compiler flags

The source layout defines the targets. If a folder contains sources for a
different platform or examples that should be built separately, exclude those
paths in `easypp.conf`. Use `[[compile]]` to pass compiler flags to specific
files or folders.

```toml
exclude = ["src/libs/**/examples", "src/libs/board/embedded"]

[[compile]]
path = "src/libs/numerics/precise"
flags = ["-DDOUBLE_PRECISION=1"]
```

Patterns are project-relative and can use `*` within a path component or `**`
for nested folders. A matching folder applies to its contents. Each flag is
one compiler argument, so write `["-DA", "-DB"]` and not `["-DA -DB"]`. Relative paths in flags such as `-Iinclude` start at
the project root. Matching compile rules are applied in file order,
after project-wide compiler flags. They also apply to the C and C++ files
that Flex, Bison or `easypp/generate.py` make for that path. Compilation databases and CMake exports
include the scoped flags and omit excluded sources.

For Qt classes, moc reads the preprocessor flags of the rules that match its
input. Easypp translates long options such as `--define-macro` and
`--include-directory` to moc's short forms. moc treats header search paths
as ordinary includes and reads `-imacros` files as headers. In a CMake export,
moc only gets definitions that apply to every source and moc input of a target.

A library can put its own `[[compile]]` rules in an `easypp.conf` at the
top of its directory. Patterns there are relative to the library. Use
`path = "**"` to match all its sources. Library rules run after the root
rules and apply only to that library's sources. The same file can declare
[source dependencies](#transitive-source-dependencies).

An include directory added with `-Ipath` can identify an internal library
when the included header lives inside it. Easypp checks fixed arguments
of `CC` or `CXX` before `src/libs`. For native C and C++ builds it then
checks `CPPFLAGS`, the language's `CFLAGS` or `CXXFLAGS`, and matching
compile rules in that order. These project headers take precedence over
installed packages with the same header name.

### Project options

Declare the choices that your program offers in `[options]` in `easypp.conf`:

```toml
[options]
ssl = false              # a switch and its default
ui = ["qt", "gtk"]       # pick exactly one, the first is the default
```

```sh
easypp build --with ssl --with ui=gtk
easypp run --with ssl,ui=gtk
```

A switch `ssl` defines `WITH_SSL=1` in every C, C++, HIP and CUDA file when it is on,
including firmware and kernel modules. The
choice `ui=gtk` defines `WITH_UI_GTK=1`. Nothing is defined for the others. Test the
macros with `#ifdef`, `#if` or `#if NAME == 2`:

```cpp
#ifdef WITH_UI_GTK
#include "ui_gtk/window.h"
#else
#include "ui_qt/window.h"
#endif
```

easypp links only the libraries and packages that the selected side includes. A build
prints the options that differ from their defaults, and `easypp info` lists them too.
`--with` and `--without` apply to one command. Use `easypp options` to see the options
and to remember a value:

```sh
easypp options              # all options and their values
easypp options ssl          # what ssl defines, builds and links, and where it is used
easypp options ssl on       # remember it for later commands
easypp options ui gtk
easypp options ui default   # forget the saved value
```

The command line wins over a saved value, which wins over the default. easypp keeps the
saved values in `build/options.toml`, and separately for each
[environment](#project-environments) in `build/environment/NAME/options.toml`. `easypp clean`
removes them and says so. `easypp jobs submit` passes them on to the job.

After a change, easypp compiles only the files that can see the macro of the option,
directly, in a header or module, or put together with `##`. Files that import a header
unit are always compiled again.

If two options take the same header from different packages, saving a value can leave
them in conflict until you change the other one too. easypp saves the value with a
warning, and builds stop with an error until the options agree.

`easypp options` also warns about names that do not match: an option that no file uses,
and a macro such as `WITH_SOUND` that the code tests but no option defines. It does not
look inside comments, strings or `src/thirdparty` for the latter. In a project with
`easypp/generate.py` it does not report unused options, because the script can write code
that uses them.

A table adds a description, or the macro that an existing project already uses:

```toml
[options]
tls = { define = "OUR_TLS", default = true, about = "Encrypt connections" }
zip = { define = "!NO_ZIP" }        # NO_ZIP is defined while zip is off

[options.crypto]
default = "openssl"
choices.openssl = { define = "CRYPTO=1" }
choices.mbedtls = { define = "CRYPTO=2" }
```

A library is left out of the build when only code that is switched off uses it, so its
packages need not be installed. Here a Qt build skips `src/libs/ui_gtk` and prints
`Skipped src/libs/ui_gtk (options)`. easypp still builds a library that nothing uses,
or that an undeclared macro such as `HAVE_X` or another platform selects.

List programs, tests, firmware boards, kernel modules and other files that belong to an
option in `paths`. The patterns
work as in `exclude` and must start with `src/`:

```toml
[options]
gui = { paths = ["src/bin/viewer", "src/tests/gui_*"] }
```

Without `--with gui`, easypp skips the viewer, its tests and the libraries that only
they use. A test that is not listed keeps the library it tests in the build, and
`easypp options` names such tests. Code that is still built cannot include a file from
`paths`, and easypp stops with an error that names the option.

For [CUDA builds](hpc.md#cuda), `cuda_sources` switches existing C++ files
to NVCC while the option or choice is selected. They still compile as C++
when it is off. Here only the GPU test disappears from a CPU build.

```toml
[options]
cuda = { cuda_sources = ["src/libs/math"], paths = ["src/tests/gpu.cpp"] }
```

When several packages install the same header, a choice can name the one to use for each
header in `headers`. Write the header as in the `#include`, and the exact name of the
pkg-config package or CMake target:

```toml
[options.blas]
default = "openblas"
choices.openblas = { headers = { "cblas.h" = "openblas" } }
choices.reference = { headers = { "cblas.h" = "cblas" } }
```

The code includes `<cblas.h>` in both cases. The build stops if the package is not
installed. If it has another name on one machine, set
[`EASYPP_HEADER_PROVIDERS`](#system-dependencies) there, which wins over the option.
`easypp options` warns about a header that no file includes.

To find unused libraries, easypp follows `#include`, C++ module imports, headers named
by a macro as in `#include UI_HEADER`, and the files that
[`easypp/generate.py`](#project-specific-generators) writes. If a macro puts the name
of a header together from parts, easypp asks the compiler. Should the compiler fail on
such a source, easypp builds every library that the source could use.

`easypp info`, `easypp options` and the search for Lmod modules do not run
`easypp/generate.py`. In a project with that script they treat every library outside
`paths` as used.

Do not set the macro of an option in `[[compile]]`, `CPPFLAGS`, `CFLAGS` or `CXXFLAGS`
too. easypp stops with an error if you do. The same holds for a package that defines the
macro with another value. Libraries in `src/libs` cannot declare options of their own. See
[options of dependencies](#options-of-dependencies) for libraries from elsewhere.

`easypp install`, `easypp export-cmake` and `easypp package` use the selected options.
A program that uses an [installed library](#installed-libraries) must see the same macros
in its headers, so easypp adds them to the pkg-config and CMake files. The program then
sees them in all of its own code too. Give an option that your public headers test a name
that no other project has:

```toml
[options]
ssl = { define = "IMAGEKIT_WITH_SSL" }
```

Macros that only the source files of a library test are not passed on.

### Environment files

Easypp reads `.env` from the project root, even when invoked from a
subdirectory. Use `--env FILE` to apply another file. Paths passed to
`--env` are relative to the directory you invoke easypp from. Values in
the explicit file take precedence over `.env`, which in turn takes
precedence over the inherited shell environment.

The files contain one `NAME=value` assignment per line. They support
single and double quotes, comments starting with `#`, and an optional
`export` prefix. Easypp reads the values literally without variable
expansion or shell commands.

```dotenv
CC="zig cc"
CXX="zig c++ $@"
```

`CC` and `CXX` accept an executable followed by fixed arguments. Easypp
appends its compiler and linker arguments, so a trailing `$@` is optional.
Library search options among the fixed arguments, as in `CC="gcc -Lsdk/lib"`,
are tracked for relinking like those in `LDFLAGS`.
To select the settings from a separate file for one build, run
`easypp build --env zig.env --release`.

### Run an external tool

Use `easypp exec -- COMMAND [ARG...]` to run a tool in the project's
environment. For example, `easypp exec -- pkg-config --cflags fftw3` checks
what a tool sees after Easypp prepares the dependencies. Put Easypp options
before `--`. Everything after it goes directly to the tool, which runs in
your current directory and returns its exit status. Your shell stays unchanged.

Use the same `--environment`, `--env` and `--release` settings as your build.
`--release` selects release dependencies. Pass the tool's own build options
after `--`. Add `--no-provision` to require existing dependencies.

Easypp sets up the native pkg-config search path and replays pinned and
saved modules. It skips source discovery, generators and compilation, so
you can [run CMake before the C++ headers exist](hpc.md#hpc-module-environments).

### Tests and diagnostics

- **Tests**: each program in `src/tests` is a test that passes when it exits
  with 0. Tests run in parallel (`-j`), each with a time limit (`--timeout`,
  60 s by default), and only failing tests show their output. GoogleTest and
  Catch2 work out of the box: a test that includes them without defining
  `main()` is linked with `gtest_main` or `catch2-with-main`. A [Unity](#unity-tests)
  test without `main()` gets a generated runner. Qt Test works
  too: write the test class with `QTEST_MAIN` and end the file with
  `#include "<file>.moc"`. Tests that use Qt run on the `offscreen` platform,
  so widget tests need no display and open no windows, and Qt's warnings
  appear in the test output. Set `QT_QPA_PLATFORM` yourself to use another
  platform. `easypp test name -- slotName` runs a single test function.
- **Errors explained**: after a compiler or linker error, easypp adds `help:`
  lines in plain language. A missing header gets the right `"library/header"`
  form, a note that Qt 5 is unsupported, or this distribution's command to find
  the package that provides it. An undefined reference is matched against the
  project: declared but never defined, defined with a different signature,
  a class member or destructor without a body, or a missing `main()`. The
  diagnostic also shows which libraries easypp inferred for the failing target.
- **Sanitizers in debug builds**: debug builds use AddressSanitizer and
  UndefinedBehaviorSanitizer (`-fsanitize=address,undefined`, with undefined
  behaviour fatal). Out-of-bounds access, use-after-free, leaks and signed
  overflow stop the program with a report naming the source line. Leaks that
  GUI and system libraries (GTK, Qt, SDL, fontconfig, Mesa, ...) keep until
  exit on purpose are suppressed, so reports are about your code. Release
  builds have no sanitizers. Debug builds of HIP and CUDA projects use
  UndefinedBehaviorSanitizer for host code. Code that uses GLib skips Clang's
  function type check, which rejects callbacks cast to types such as `GFunc`.
  Use `--no-sanitize` to turn off the Debug sanitizers.

### Unity tests

[Unity](https://github.com/ThrowTheSwitch/Unity) is a C test framework that
distributions rarely package. Declare it as a
[source dependency](#git-and-local-source-dependencies) in `easypp.conf`.

```toml
[dependencies]
unity = { git = "https://github.com/ThrowTheSwitch/Unity.git", tag = "v2.7.0", files = ["src", "LICENSE.txt"] }
```

Easypp compiles `unity.c` and puts Unity's `src/` folder on the include path,
so tests write `#include <unity.h>`. A copy in `src/thirdparty/unity/` works
the same way. For Unity installed from source in `/usr/local`, write
`#include <unity/unity.h>` and easypp links `libunity`. Unity installed with
Meson provides a pkg-config file, so `<unity.h>` works.

A test that includes `unity.h` without defining `main()` gets a generated
runner. It calls every function defined as `void test_name(void)`, in source
order. Unity's `spec` and `should` prefixes also work. Unity reports failures
against the test file and the line of the failing assertion.

```c
#include "score/score.h"
#include <unity.h>

void test_counts_points(void)
{
    TEST_ASSERT_EQUAL_INT(3, score(3));
}
```

Define `setUp()` and `tearDown()` only when you need them. The runner also
calls `suiteSetUp()` and `suiteTearDown()` when the test defines them. It
cannot call `static` test functions, and easypp warns about them. A test that
defines `main()` runs its own tests with `RUN_TEST`. `easypp export-cmake`
writes the runner into the CMake build tree, so re-export after adding tests.

### Incremental builds and caching

- **Builds are incremental and parallel**: clang depfiles track headers,
  and anything whose flags changed is rebuilt.
  Easypp keeps `compile_commands.json` up to date at the project root, where
  clangd, VS Code and CLion look. `easypp watch` keeps it up to date while you
  edit: adding a file, a library or a system `#include` updates it within half
  a second, without building. In Qt projects it also runs moc, uic and rcc, so
  a new `ui_form.h` exists as soon as `form.ui` is saved. The watcher also
  tracks generator inputs outside `src/`, including assets named in a Qt
  resource manifest and files imported by SOAP schemas.
  Editing `.env` or the file selected with `--env` reloads the environment.
  Removing an override restores the project or shell value. If you save a
  file with an invalid assignment or misquoted flags, the watcher keeps
  the previous compilation database until you fix it.
  The watcher rechecks `easypp.conf`, package manifests, lockfiles and
  installed package metadata. It also tracks `.pc` files in
  `PKG_CONFIG_PATH` and `PKG_CONFIG_LIBDIR` for native builds, or in the
  target sysroot for cross builds. If dependencies are missing or out of date,
  run `easypp deps install` in another terminal with the same profile.
  The watcher keeps the last compilation database and picks up the
  installation without restarting. For local source dependencies, it
  watches the installed copies under `src/thirdparty/.easypp/`. Run
  `easypp deps install` after editing an external checkout to refresh them.
  Commands that update one project take turns, including builds, watch
  refreshes, and cleanup.
- Local `run`, `debug` and `test` commands release the project lock before
  starting the program. Each uses a temporary directory under
  `.easypp-runtime/` for the executable, project shared libraries, built
  helper programs and generated translation catalogs. Easypp uses hard
  links where possible and copies otherwise. A concurrent build or clean
  can then proceed while the program runs. The executable path seen by the
  program or debugger includes the temporary directory.
  Easypp removes the temporary directory when the program ends, also after
  Ctrl+C. If Easypp itself is killed, a later run on Linux removes the
  leftover directory after a day, unless another run is using it.
- Ctrl+C goes to the running program or debugger, and Easypp waits for it
  to end. A program can save its work, and a debugger pauses. On Linux and
  macOS, `SIGINT`, `SIGTERM` or `SIGHUP` sent only to Easypp is passed on to
  the program once.
- Before reusing a result, Easypp checks the recorded command and metadata
  for its outputs, including dependency files. If an input changes while
  a command runs, **run the build again**. The next build compares input
  times with the start of that command. On Unix, Easypp also checks inode
  change times for ordinary source files, so restoring their modification
  times usually still triggers a rebuild.
- Easypp tracks response files such as `@flags.rsp`, `-Wp,@macros.rsp`
  and `-Wl,@link.rsp`, including nested references with shell-style quoting.
  `easypp watch` repeats discovery when a response file changes. Changing
  a linker response file alone triggers a relink. Build reports
  record the paths and SHA-256 digests so `--frozen` detects edits.
- Adding a header can change which file the compiler selects even if the
  previous depfile omitted it. Easypp checks explicit include directories
  supplied directly (including `--include-directory`), through `-Wp,` or
  `-Xpreprocessor`, in response files, or through `CPATH`, `C_INCLUDE_PATH`
  and `CPLUS_INCLUDE_PATH`. For quoted includes it checks the directory
  containing the including file, even for an external header. For literal
  paths in scanned project files, such as `#include <pkg/value.h>` and
  `__has_include("pkg/optional.h")`, Easypp also checks the corresponding
  subdirectories, including every directory between the search root and the
  header, so switching an intermediate symlink is visible. For relative
  literal paths in `__has_include`, Easypp also detects when a symlink
  target appears or disappears outside the search directory. Removing a
  whole search directory also triggers a rebuild. A presence check alone
  does not add a link dependency, except with Clang in a file that needs macro
  include discovery. Clang reports existing headers tested by `__has_include`
  as dependencies, and Easypp cannot tell them apart from a macro include.
- If the compiler recorded `fallback/pkg/value.h` with `-Ifirst -Ifallback`,
  adding `first/pkg/value.h` can change the result. Easypp checks for the
  same relative path under other explicit search roots when deciding whether
  to recompile or repeat macro include discovery. It checks the candidate
  itself too, so a dangling `first/pkg/value.h` link is noticed when its
  target is created elsewhere. This also covers headers
  selected by macros and external headers. A quoted macro include can
  originate in a source file or in another header. Easypp checks the
  directories of both. For `-include` and `-imacros` (also spelled
  `--include` and `--imacros`), it checks the working directory first
  and tracks redirected files under the include search roots.
- The linker tracks explicit object and library paths and library candidates
  in directories supplied through `-L` or, for native builds, `LIBRARY_PATH`.
  This includes arguments passed through `-Wl,`, `-Xlinker` and response files.
  Easypp also tracks GNU linker scripts passed with `-T`, `--script` or
  `--default-script`, explicit `.ld` and `.lds` files, and export maps passed
  with `--version-script`. Easypp follows literal `INCLUDE` directives in
  linker scripts using the working directory and explicit library search
  paths. Editing these inputs triggers a relink. If a script uses
  `INPUT`, `GROUP`, `STARTUP` or `SEARCH_DIR`, or Easypp cannot read it
  as UTF-8, Easypp reruns the linker on each build. Unchanged object
  files can still be reused.
- Easypp checks symlinks in header and library paths, including links
  reached through other links. For example, if `sdk/stable` points to
  `current`, replacing `sdk/current` can trigger recompilation or relinking
  even when the new SDK files are older.
- Native builds also track the files reported by code generators in their
  dependency files. Redirecting a directory symlink to an older GLib asset
  outside `build/` triggers resource generation even if the manifest is unchanged.
- On Unix, Easypp also records which file each input outside `build/`
  selected (its device and inode), and which directory each explicit include
  search root selected. Moving a prepared tree into place, as in
  `mv sdk previous && mv next sdk`, therefore triggers recompilation or
  relinking even though every path stays the same and the new files are
  older. Another cluster node, a recreated container or a restarted system can
  give the same system headers other numbers. There, Easypp compares the
  modification time and size of local inputs instead, so an unchanged project
  is not rebuilt. On Windows, it compares the creation time, modification time
  and size instead, so copying an older version over a file triggers a rebuild.
- If you suspect a stale result after changing implicit toolchain search paths
  or replacing a sysroot, run `easypp clean`. This can also be necessary when
  an optional nested header has no matching path in the previous depfile and
  the presence check uses a macro operand or occurs only in an external
  header. The checks use filesystem metadata.
  Keep the build directory private and discard it if you cannot trust its contents.
- easypp uses a **compiler cache** automatically when `ccache` or `sccache`
  is on `PATH`. With both installed, easypp uses `ccache` for ordinary compilation
  and `sccache` for C++ modules and header units. Easypp turns off the cache fast
  modes that only re-check the files opened when an entry was stored (`ccache`
  direct mode, `sccache` preprocessor cache mode), so preprocessing runs again
  and a header that becomes visible later cannot hit a stale object.
  If a cache launcher returns a dependency file listing a missing input,
  Easypp retries that compilation directly. When the compiler name itself
  points to the cache, Easypp retries once with `CCACHE_RECACHE` or
  `SCCACHE_RECACHE` set, which replaces the cache entry.
  When a compiler name on `PATH` points to a ccache or sccache executable,
  Easypp tracks both the cache and the underlying compiler. For ccache,
  a nonempty `CCACHE_PATH` selects the compiler search path.
  Module cache entries are scoped to a checkout because compiled interfaces
  can embed absolute paths.
  When neither is available,
  the first compilation prints `Missing cached build, building from scratch`.
  Compiler cache entries can be reused after `easypp clean`.
- **Discovery cache**: `build/easypp.db` (an embedded Turso database) stores the
  compiler's search paths, the parsed pkg-config index, which system library
  each header maps to, and each source file's `#include` list. On Unix,
  include and module scans check file identity as well as time and size.
  Replacing a read-only snapshot header with another of the same size and
  timestamp refreshes the selected libraries. Native projects
  can reuse host discovery through the [toolchain cache](#toolchain-cache) in
  the user cache directory. Cross-target settings, Conan
  metadata, and explicit compiler flags use project-local discovery.
  Easypp refreshes discovery when the toolchain, its search paths, or
  pkg-config files change, including edits made in place.
  Named modules also cache Clang's dependency scan and track its source and
  header inputs. Easypp checksums discovery records and generator plans.
  A checksum mismatch triggers fresh discovery or planning.
  `--no-cache` bypasses discovery caches.

### Toolchain cache

Native projects share the compiler search paths and installed libraries that
easypp detected, so a new project does not have to detect them again. This is
the only cache that easypp keeps outside your projects. `easypp clean` leaves it alone.

```sh
easypp cache          # show where it is and how much space it uses
easypp cache clean    # remove it
```

The records are in `~/.cache/easypp/toolchains`, or `~/Library/Caches/easypp/toolchains`
on macOS. `XDG_CACHE_HOME` replaces the user cache directory. Set `EASYPP_CACHE_DIR` to an
absolute path to store them in its `toolchains` folder instead, for example when
your home directory has a small quota. Both commands accept `--env FILE`.
Cleanup applies to the whole selected cache. It rejects symlinked cache
directories and leaves recent temporary files alone while writers finish.

Each combination of compilers and search paths has its own record, usually a few
hundred KiB. Easypp keeps the 64 most recently used and removes the others when it
adds one. Compiler caches such as ccache and package managers such as Conan
store their files separately, and these commands do not count them.

## Comparing build environments

Run `easypp build --report` to write `build/debug/build-report.json`.
Use `easypp build --release --report` for the Release profile. The report
records a successful user-space build, including the compiler versions,
selected dependencies, library providers, build flags, compiler and linker
search-path variables, and loaded Lmod modules. Compile rules for Flex and
Bison grammars and Qt moc headers are recorded under their input paths.
Regenerate older reports if they lack these rules or search-path variables.
Package versions and metadata paths are included when pkg-config
provides them.

To investigate a build that only works on one machine, generate a report on
each machine with the same profile and compare them. The report describes the
environment. It can contain machine-specific paths and compiler flags.

To require the same recorded environment before building, save the report
with the project and run with the original build options:

```sh
easypp build --release --frozen expected-build.json
```

Frozen builds compare the report before compiling project sources and stop at
the first difference. Recording and checking a report both rediscover
dependency flags so that an in-place metadata edit is visible. The checkout can move, but system paths, compiler
versions, flags, and loaded modules must match. Load the recorded HPC modules
and install any Conan dependencies separately. For CUDA sources, select the
recorded architecture with `easypp cuda-arch` first so the build can run
without a prompt.

Frozen mode also checks the resolved directories in `LD_LIBRARY_PATH` and
records redirects in explicit include and library search paths, including
`-rpath` and `-R` entries, `--sysroot` and `-isysroot`, and files passed to
`-include` and `-imacros`, including files found through `-I`.
A relative run path is resolved from the project
root. Switching an SDK symlink can therefore invalidate a
report even when the flag text stays the same. Missing paths outside the
`build` directory are recorded too, so creating one of them also invalidates
the report. Regenerate older reports that lack these records.

Frozen mode supports user-space builds and compares recorded metadata. Some
dependencies only report their provider and flags. A directory check cannot
detect a library replaced in place or predict a loader's choice at runtime.

In a prepared environment, put the intended pkg-config installation first in
`PKG_CONFIG_PATH` when multiple installations provide the same package name.
For an isolated SDK, set `PKG_CONFIG_LIBDIR` to its metadata directories and
clear inherited `PKG_CONFIG_PATH` entries. Verify the selected provider with
`easypp info --explain` before recording the reference build.

The report records the values of [project options](#project-options), including saved
ones. If they differ, a frozen build names each option and the arguments that repeat the
recorded build, such as `--with ssl`.

For grading, record the environment used to build the tests separately. This
captures test-only dependencies, the selected test executables, the arguments
passed after `--`, the timeout per test, and SHA-256 hashes of visible files
throughout `src/tests`, including headers and fixtures. Use the same profile,
test selection, arguments, timeout, and test files when checking the report.
Keep test helpers and fixtures under `src/tests` to include them in the check.
Re-record older test reports that lack the `test_files` or `test_invocation`
field.

```sh
easypp test --release --report
cp build/release/test-build-report.json expected-tests.json
easypp test --release --frozen expected-tests.json
```

Easypp checks the test file hashes before and after compilation with
`--report` and `--frozen`. If they change or easypp cannot read a visible
fixture, it stops before writing a report or running the tests.
A mismatch with a frozen report stops the build before
compilation. The test command returns the suite's exit status.

Tests can launch a project executable from `../bin/` relative to the test
executable. Build it with `easypp build --binaries` using the same profile,
target, and linkage. Easypp keeps already built programs available throughout
the test run, including during a concurrent clean.

Use `easypp build --libs`, `easypp build --binaries`, or `easypp build --tests`
to select user-space targets. You can combine the flags. Binaries and tests
also build project libraries. Selective builds remove stale outputs from
the selected categories and preserve outputs from unselected executables.
For example, after deleting a source from `src/bin/demo/`, `easypp run demo`
removes its stale object and dependency file while leaving other programs
and tests alone. Existing sources in unselected targets keep their last
compile commands in `compile_commands.json`. Shared module caches are cleaned
on a full build.
Automatic Lmod and EasyBuild discovery follows the build selection. The
Conan recipe and the selected module stack still apply to the whole project.
`--tests` compiles test executables without starting them, so cross-target
tests can be built before an emulator is available. `easypp test` discovers
the same categories as `build --tests` and runs the matching tests. Use
`easypp test --report` to record the arguments and timeout for frozen grading.
The native runner works without ReFrame. See [Testing with ReFrame](hpc.md#testing-with-reframe)
to run the same tests through a cluster launcher or add MPI and performance checks.

Use `--results` to save machine-readable outcomes for a grading script.

```sh
easypp test --release --frozen expected-tests.json --results results.json
```

Provide a fresh path for each run. Easypp checks the directory before
building and never overwrites a file created while tests run. Keep reports
outside `build/` if you want to retain them across builds and cleanup.
A report with `status: "completed"` contains
the suite status and per-test outcomes, durations, exit codes or signals, and
bounded failure output. Easypp writes it even when a test fails or times out.
A report with `status: "error"` contains the failing phase (`setup`, `build`,
or `run`) and its error message. If a test cannot launch or be supervised, the
report also includes the results from the other tests and records that test as
`"outcome": "error"`. Compiler diagnostics still appear in the terminal.
If you interrupt a running suite, `interrupted` is true. Tests stopped by
the runner have the outcome `interrupted`, and `not_run` counts those
that never started.

Use `--results feedback.md` for a report students can read or instructors can
attach to feedback. It includes a summary, each test's outcome and duration,
and the captured output from failures. Setup and build errors appear with the
phase and error message. The [grading walkthrough](getting-started.md#grading-an-assignment)
uses these reports with a reference solution and a student checkout.

## Shared libraries

Use the same source layout and includes for static and shared builds.
Static archives are the default. Use `--linkage shared` to build shared
libraries on Linux and on the [experimental macOS and Windows hosts](development.md#experimental-macos-and-windows-support).
Programs and tests can find the libraries from any working directory.

| Host | Outputs for `src/libs/codec/` under `build/shared/debug/` | Runtime lookup |
|---|---|---|
| Linux | `lib/libcodec.so` | Relative to `$ORIGIN` |
| macOS | `lib/libcodec.dylib` | `@rpath/libcodec.dylib` with paths relative to `@loader_path` |
| Windows with MinGW | `bin/libcodec.dll` and `lib/libcodec.dll.a` | DLLs beside programs and copies beside tests in `tests/` |

On Windows the linker exports symbols automatically. It uses the import
library (`.dll.a`) when linking clients. Easypp rebuilds the DLL and import
library together if either goes missing.

When compiling a shared library, easypp defines `<target>_EXPORTS` from the
library directory name. For example, `src/libs/codec-core/` gets
`codec_core_EXPORTS`. The library's export header can use this definition to
select the appropriate visibility attributes. Static builds and consumers of
the library compile without its definition.

```sh
easypp build                          # static archives in build/debug/lib/
easypp build --linkage shared         # shared build in build/shared/debug/
easypp run --linkage shared
easypp test --linkage shared
```

Build both ways to produce both variants. The flag also works with
`--release`, Linux cross targets, and `export-cmake`. Use
`easypp clean --linkage shared` to remove the shared build tree.
`easypp clean --linkage static` removes the native static Debug and Release
profiles while keeping shared builds, cross builds and dependency installations.
Add `--target` to select a cross build or `--environment NAME` to select a
named environment. Plain `easypp clean` removes the entire `build/` tree.
Keep `build/` and the directories leading to the selected target as real
directories. Cleanup refuses to follow symbolic links along that path.
HIP and CUDA projects currently use static linkage.

With static linkage, `run`, `debug`, and `test` compile the libraries required
by their selected programs. Use `build --libs` to build every library. Shared
builds keep available libraries up to date for programs that load plugins at
runtime.

## Git and local source dependencies

Declare source libraries in the project's `easypp.conf`. They work on their
own or alongside [packages](#dependency-managers) from Conan, vcpkg or Spack. No system installation is needed for
these libraries.

```toml
[dependencies]
battery = { git = "https://github.com/lattice-land/cuda-battery.git", tag = "v1.5.9" }
cpp-peglib = { git = "https://github.com/ptal/cpp-peglib.git", rev = "245b59446d424b499b316ee77ec59de18443de23" }
solver = { path = "../solver", files = ["include", "src"] }
```

Easypp can write the Git entries for you. Give it the address of the repository:

```sh
easypp deps add --git https://github.com/lattice-land/cuda-battery --name battery
easypp deps add --git gitlab.com/correaa/boost-multi
easypp deps add --git gitlab.com/correaa/boost-multi --tag v0.91.0
```

* Without `--tag` or `--rev`, easypp picks the highest dotted version among
  tags such as `1.2.3`, `v1.2.3`, `release-1.2.3` and `boost-multi-1.2.3`.
  It considers single numbers only when there are no dotted versions, since
  they can be dates or moving tags. With both `v2` and `v1.2.3`, use
  `--tag v2` to select `v2`. Easypp skips release candidates and other
  names. If no tag fits, it lists some and asks you to choose.
* It records the tag and its commit, so a moved tag cannot change your build.
* The library gets the name of the repository, or the one in `--name`.
  Use `--name` if a library in `src/libs` or `src/thirdparty` already has that name.
* Run the command again to move to the newest release. It keeps `files`, `with`
  and your comments.
* Easypp stages the source files and installs any required packages before
  updating `easypp.conf`. If package selection or installation fails, the
  previous source copies and pins stay in place.
  The library always goes to the main `[dependencies]`, also with
  `--environment`. A local path such as `../repo` starts at the project root.
* Easypp does not search for repositories. Check that the address belongs to the
  project you want, because its code becomes part of your build.

The rules for each entry are:

* Use a credential-free HTTPS URL or a local Git repository such as
  `git = "../repo"`. Specify a tag, a full 40-character commit ID in `rev`,
  or both. With both, easypp checks that the tag resolves to that commit.
  Tags can move between fresh checkouts. Pin `rev` for repeatable builds.
* Fetches read `http.proxy`, `http.sslCAInfo`, `http.extraHeader` and
  `url.<base>.insteadOf` from your Git configuration, including
  `http.<url>.*` settings for one server. HTTP and SOCKS proxies work. If a
  server asks for a login, easypp uses your Git credential helpers and
  otherwise fails without prompting.
* Use `path` for a working tree, including uncommitted changes. Relative
  paths start at the project root. Add `path = "../cuda-battery"` to the
  `battery` entry above to try local edits. It takes precedence over Git.
  Remove the field to restore the Git version.
* By default easypp copies visible top-level files and the `include/`,
  `src/` and `source/` directories. Set `files` to select top-level files
  and directories explicitly. Easypp also copies the library's top-level
  `easypp.conf` when present. A relative symlink can point to another
  selected file or directory. EasyPP copies its contents into the cache
  as ordinary files. Absolute, missing, circular and out-of-tree links
  are rejected, as are directory copies containing other directory copies.

By default Easypp builds these libraries using the usual `src/thirdparty`
layout. It does not run upstream CMake or resolve nested `FetchContent`
declarations. To run an upstream build explicitly, see
[build plugins](#build-plugins).
For the default layout, `easypp export-cmake` defines the libraries in
`cmake/thirdparty/<name>/CMakeLists.txt` and leaves the verified copies unchanged.
Only use sources you trust.

For example, Boost.Multi includes a compatibility link from `include/multi`
to `include/boost/multi`. Both include paths work with this declaration.

```toml
[dependencies]
boost-multi = { git = "https://github.com/correaa/boost-multi.git", tag = "v0.91.1" }
```

```sh
easypp deps install                 # optional, build also prepares sources
easypp build --release --report
easypp build --release --no-provision --frozen build/release/build-report.json
```

Easypp verifies and reuses copies under `src/thirdparty/.easypp/<name>/`
without contacting Git again. An ordinary build refreshes changed declarations
and local files. Reordering or repeating entries in `files` and changing the
case of a hexadecimal commit ID keep the cached revision. Git tag names
remain case-sensitive. To resolve a tag again, move its cached directory aside and
run `easypp deps install`. Keep edits in the original working tree.
`--no-provision` and `--frozen` fail if a copy is missing or stale.

Easypp stages the entire dependency update before replacing any cached
copies. If the process stops during replacement, the next build or
`easypp deps install` restores the previous copies before resolving the
current declarations. Once `deps add` has written the new `easypp.conf`,
recovery keeps the matching new copies. Recovery also works with
`--no-provision`. If you changed the manifest, restore its previous version
to rebuild the old graph offline. `easypp info` (including `--check` and `--explain`) and
`easypp options NAME` report pending recovery and leave the copies and the
recovery journal untouched.

Build reports record each declaration, the resolved Git commit when applicable,
and a SHA-256 digest of the copied tree. Batch submissions snapshot these
copies so workers can build without access to the original checkouts.

### Build plugins

If a Git or local dependency needs its own build system, set `build` in
the project's `easypp.conf`. Easypp looks up `easypp-build-<name>` on
`PATH`. For example, a company can install `easypp-build-internal` and
select it with `build = "internal"`. No change to Easypp is required.

The [reference CMake plugin](../plugins/easypp-build-cmake) requires
Python 3, CMake and a project that installs pkg-config metadata. From an
Easypp checkout, install it in a directory on your `PATH` with the following command.

```sh
install -Dm755 plugins/easypp-build-cmake "$HOME/.local/bin/easypp-build-cmake"
```

In your application, declare the source as usual and select the plugin.

```toml
[dependencies.solver]
path = "../solver"
build = "cmake"

[dependencies.solver.build_options]
SOLVER_BUILD_TESTS = false
```

Run `easypp build` to prepare the dependency for the selected profile
and linkage. For example, use `easypp build --release --linkage shared`
before a shared Release build with `--no-provision`. For the default
static linkage, `easypp deps install` also prepares the dependency.

The CMake plugin passes each option as a CMake cache definition. It
accepts strings, numbers and booleans. Easypp passes the options to
other plugins unchanged. Use `build_options` for plugin settings.
The `with` field is for libraries built directly by Easypp. When a plugin
builds the library, Easypp still follows its dependencies but leaves its
native compile rules and option macros out of the application.

* Only the root project can select plugins. A dependency can reference
  a library for which the project selected a plugin. It cannot itself
  declare `build`. Easypp never guesses, downloads or substitutes a plugin.
* **Trust the project, plugin and upstream sources before building.**
  Plugins and upstream scripts run with your permissions and can access
  files and the network. The private directories are not a sandbox.
* By default plugin inputs include all top-level files and directories,
  including hidden ones, except Git metadata, the source record and nested
  Easypp dependency caches. Use `files` to restrict the copy. The usual
  source link checks apply. Easypp skips native compilation of these sources.
* Plugins run after package installation and in dependency order. Native
  builds discover the installed libraries through their `.pc` files.
  For static plugin builds Easypp uses `pkg-config --static` to include
  `Libs.private` and `Requires.private`.
  Cross targets are unsupported. `export-cmake` consumes the prepared
  metadata. Keep the installation available and re-export after it changes.
* Easypp checks the source digest, plugin path and contents, options,
  compiler identities, toolchain environment and prepared package metadata.
  It also checks the installed files before reuse. `--no-provision`,
  `--frozen` and inspection commands never run the plugin. They need a
  current installation and the executable on `PATH` to verify its identity.
  Run `easypp clean` to discard old prefixes or rebuild after changing a
  tool or runtime used internally by the plugin.
* Frozen reports record the plugin executable and its digest. After cleaning,
  prepare the same dependencies again before using `--frozen`. The new private
  installation directory can have a different random suffix, including
  when a compiler definition names that directory. Changes to the plugin
  executable or the definition still invalidate the report. Regenerate
  older plugin reports that lack the executable identity.

See [writing a build plugin](build-plugins.md) for the versioned protocol.

### Transitive source dependencies

Easypp follows `[dependencies]` in the `easypp.conf` at the top of each
source dependency, including libraries in `src/libs/` and `src/thirdparty/`.
For example, an application can depend on a local parser.

```toml
# Application's easypp.conf
[dependencies]
parser = { path = "../parser" }
```

The parser declares its own dependency and compiler flags.

```toml
# ../parser/easypp.conf
[dependencies]
cpp-peglib = { git = "https://github.com/ptal/cpp-peglib.git", rev = "245b59446d424b499b316ee77ec59de18443de23" }

[[compile]]
path = "src"
flags = ["-DPARSER_TRACE=1"]
```

`easypp build` prepares both libraries. Only the parser's sources under
`src/` receive the flag. If a library only declares dependencies in another
build system, list those dependencies in the application manifest.

* Relative paths in a local library start at that library's directory.
  Git manifests cannot select a local working tree. A library fetched over
  HTTPS can request only other HTTPS repositories.
* To use a working tree throughout the graph, declare the same name with
  `path` in the application's `[dependencies]`. For example, add
  `cpp-peglib = { path = "../cpp-peglib" }` to override the parser's pin.
* Matching declarations share one copy. Otherwise easypp reports the two
  conflicting chains for the same name. Align their declarations or use a
  project path override. Cycles are errors.

### Options of dependencies

A source dependency can declare [project options](#project-options) in its own
`easypp.conf`. Select them in `with`:

```toml
[dependencies]
net = { git = "https://example.org/net.git", tag = "v1.0", with = ["ssl", "ui=gtk"] }
```

* A switch is on if the project or any library asks for it, or if it is on by default.
  Nobody can turn off a switch of a dependency.
* If two of them ask for different choices of one option, easypp stops and names both.
  Without any request, the default applies.
* `easypp options` lists the options of each dependency and who asks for them. `--with`,
  `--without` and saved values only apply to the options of the project itself.
* Changing `with` does not fetch the dependency again.
* The macros apply to the whole build, because the project includes the headers of its
  dependencies. If two options have the same macro, both must give it the same value.
  Otherwise easypp stops. Give one of them another macro with `define`.
* A library that you copied to `src/thirdparty/` uses the defaults in its own
  `easypp.conf`. Edit that file to change them.

## Project environments

Use the top level of `easypp.conf` for the default build. Add an environment
when a laptop and a cluster need different providers for the same source.
This example builds against zlib from Conan locally and Spack on a cluster.

```toml
[dependencies]
conan = ["zlib/1.3.1"]

[environment.hpc.dependencies]
spack = ["zlib"]

[environment.hpc.slurm]
nodes = 2
tasks_per_node = 4
```

```sh
easypp build --release --report
easypp build --environment hpc --release --report
easypp run --environment local --backend local --release
```

Easypp selects an environment in this order.

1. `--environment NAME` selects a profile. The reserved name `local` uses the
   top-level defaults and skips module discovery.
2. `EASYPP_ENVIRONMENT` selects a profile for the shell or site.
3. On Linux, an active Slurm job, an initialized Lmod shell (an absolute
   `LMOD_CMD`), or requesting Slurm selects `hpc` if it exists. This also
   applies when `jobs submit` detects a Slurm backend.
4. Otherwise, Easypp uses the defaults. Installing Spack alone does not
   activate a profile. Spack can also be the default provider.

Other names such as `environment.aion` are opt-in. An unknown name or
missing required provider fails the build. Use `--verbose` to see the
selection. `--env FILE` loads variable assignments and `--backend` selects
where a program runs. For a local run inside an allocation, specify both
`--environment local` and `--backend local`.

An environment inherits common sources, compile rules and project settings.
Its optional `dependencies` table replaces the default native package list.
An empty table requests no project packages. This table only takes package
lists. Declare Git and local sources in the main `[dependencies]`, which every
environment shares. A library may supply its own matching table. Easypp combines the selected library requirements
with the project's list and checks for conflicts. Each build uses one native
package manager. [Lmod and EasyBuild](hpc.md#hpc-module-environments) can
prepare its compiler and modules before installation.

`easypp deps add --environment hpc --spack zlib` edits the selected table.
The first such entry starts a replacement list. For a named environment,
build outputs (including firmware images) and generated package manifests
live under `build/environment/NAME/`. Local builds keep the usual `build/`
layout. When switching environments, a selective build drops entries from
the previous environment in the project's `compile_commands.json`.
The build report records the selection, and a frozen build checks it.
Use `easypp clean --environment hpc` to remove that environment's builds,
or `easypp clean --environment local` to keep the named environments.
An unqualified `easypp clean` removes all of them.

## Dependency managers

For a simple native build, list the packages of one provider in the
`[dependencies]` of `easypp.conf`. The same table can declare
[Git and local sources](#git-and-local-source-dependencies).

```toml
[dependencies]
conan = ["fmt/11.0.2", "zlib/1.3.1"]
# Alternatively, replace the conan line with one of these
# vcpkg = ["fmt", "zlib"]
# spack = ["hdf5+mpi", "zlib"]
solver = { path = "../solver" }
```

A list names packages for `conan`, `vcpkg`, `spack` or `mxe`. A table in
braces describes one source library. Files written before December 30, 2026
may have the lists in `[packages]`, which Easypp now rejects. Rename that
table, or move its lists if the file already has `[dependencies]`. Do the
same for `[environment.NAME.packages]` and `[target."NAME".packages]`.

Easypp combines these lists with those in reachable source libraries.
Repeated specifications install once. Conflicting versions or providers
stop the build.
Use `easypp deps install` to prepare packages explicitly or let the first
build install them. Use `easypp build --no-provision` to require an existing
installation. Both `deps add` and `deps install` can install packages, so
they reject `--no-provision`. The `--build-missing` option applies only to Conan.

To edit the list from the command line, choose the command for your
provider. Each of the first three commands is for a separate native project.
The [MXE setup](platforms.md#cross-compiling-for-windows-with-mxe) can
coexist with any native provider.

```sh
easypp deps add --conan fmt/11.0.2 --release
easypp deps add --vcpkg fmt
easypp deps add --spack 'hdf5+mpi'
easypp deps add --mxe zlib --target x86_64-w64-mingw32.static
```

For a library that these managers do not have, use
[`deps add --git`](#git-and-local-source-dependencies).

These commands update `easypp.conf` after a successful install.
Adding a new version of an existing package replaces that entry.
Without a provider flag, `deps add` still edits `conanfile.txt`.

Easypp writes generated manifests under `build/deps/`. Cleaning the build
also removes that generated environment, including any generated Spack lock.
Use a project manifest for advanced provider settings, vcpkg baselines or
a committed Spack lock. A project `conan.lock` also applies to inline Conan
requirements. Avoid declaring the same provider in both places.

Without a package list, Easypp selects a dependency manager from the
manifest at the project root.

| Manifest | Manager |
|---|---|
| `conanfile.txt` | Conan 2 |
| `vcpkg.json` | vcpkg in manifest mode |
| `spack.yaml` | Spack environment |

If a project has several manifests, select one in `easypp.conf`:

```toml
dependency_manager = "vcpkg"
```

The other values are `"conan"`, `"spack"`, and `"none"`. With no manifest
and no selection, Easypp uses its usual system dependency discovery.

Builds install missing or stale managed dependencies. Use
`easypp deps install` to install explicitly, or `--no-provision` to
require an up-to-date installation. For managed libraries, Easypp reads
the selected manager’s pkg-config files. Linux cross targets use
packages from their sysroot.

When environments inherit a project manifest, each keeps its own Conan
metadata, vcpkg installation and installation records. Prepare an environment
with `easypp deps install --environment lab` before using `--no-provision`
there. The package managers can still reuse their shared caches.

### Conan

With pkg-config and Clang installed, add a dependency from the project directory.
Easypp uses Conan 2 on PATH or installs it for your user with pipx or uv.
If no default Conan profile exists, easypp detects a local Clang profile.
If setup or dependency installation takes more than 10 seconds, easypp
prints the current operation and elapsed time. Conan's output continues to
stream while easypp waits.

```sh
easypp deps add zlib/1.3.1 --release
easypp build --release
```

This writes the reference to the `[requires]` section of `conanfile.txt`
after a successful install. Adding another version of the same package replaces
its reference. Check the manifest into version control. On a fresh checkout,
`easypp build --release` installs the recorded dependencies before compiling.
`run`, `test`, and `debug` do the same when their dependencies are missing or
the manifest has changed. These commands let Conan build missing binaries.
Conan can execute package recipes and build scripts from the configured remotes,
so use automatic dependency installation with projects and remotes you trust.
Use `easypp deps install --release` to install explicitly, with `--build-missing`
if needed.

For a prepared classroom or CI environment, run `easypp build --no-provision`
or pass the same flag to `run` or `test`. Easypp uses existing Conan metadata
for the selected profile and stops with an install command if that metadata
is missing or stale. The flag also disables Conan bootstrapping and EasyBuild
provisioning. It can be used independently of `--frozen` and still allows
loading installed Lmod modules.

Use ordinary includes such as `#include <zlib.h>`. Conan generates pkg-config
metadata under `build/conan/release/`. Omitting `--release` selects a separate
Debug installation from the same manifest. The manifest pins direct
requirements. Commit a Conan lockfile as well to pin the resolved recipe graph.
Configure exported CMake builds for the profile used to run `easypp export-cmake`.

See [the compressed JSON example](https://github.com/tcanabrava/easypp-examples/tree/main/default/conan/conan-json/README.md) for zlib,
nlohmann/json, and GoogleTest in one project.

### vcpkg

Put `vcpkg` on PATH or set `VCPKG_ROOT` to its installation. List ports in
`vcpkg.json` and use the manifest’s baseline and overrides to control versions.
Easypp installs into `build/vcpkg/` and selects Debug or Release pkg-config
files from the same triplet installation. It defaults to the native Linux or
macOS triplet. Use `VCPKG_DEFAULT_TRIPLET` to select a compatible triplet.

If you prepared dependencies with Easypp before `4fc35fd`, run
`easypp deps install` once per vcpkg environment before the next
`--no-provision` build. This refreshes the installation record, which
now has a separate filename from the generated `vcpkg.json`.

### Spack

Put `spack` on PATH and commit `spack.yaml` together with `spack.lock` if
you want to pin the resolved packages. Easypp uses the environment’s default
view, `.spack-env/view`. Set `view: true` in the manifest to enable it.
Spack supplies the same view to Debug and Release builds and to all project
environments that inherit this manifest. For separate views and lockfiles,
list Spack packages in each environment's `dependencies` table.

For projects with a hand-written `vcpkg.json` or `spack.yaml`, edit that
manifest directly to add or change a dependency.

## Installing a project

Run `easypp install` to build and copy the project's programs, libraries,
headers, development metadata and runtime data into one folder. Use
`--prefix` with an absolute path to choose its location on any host.

| Host | Default destination | Run a program named `demo` |
|---|---|---|
| Linux | `/usr/local`, falling back to `~/easypp` on permission errors | `/usr/local/bin/demo` or `~/easypp/bin/demo` |
| macOS | `install/` in the project | `./install/bin/demo` |
| Windows with MinGW | `install/` in the project | `.\install\bin\demo.exe` |

For example, to install an optimized build with shared project libraries,
run `easypp install --release --linkage shared`. Move the **whole folder**
to keep programs in `bin/` together with their libraries, headers in
`include/` and assets in `share/`. Tests and intermediate files stay in
the build tree. You can run `easypp clean` after installing outside `build/`.

Linux and macOS programs find project libraries in `../lib` relative to the
executable. On Linux, external SDK libraries must still be available on the
destination machine.

On Linux, installing or packaging a program that links plugin-built shared
libraries requires `patchelf`. Easypp follows the program's recorded library
dependencies through the plugin directories, copies the required libraries
under their runtime names into `lib/` and adjusts the installed copies to use
relative paths. Keep the whole folder together when moving it. Libraries
loaded dynamically by name may require separate setup.

On macOS, Easypp follows the dylib references in each program and library.
It copies non-system dylibs it can locate into `lib/`, including dependencies
of those dylibs. It checks runtime paths from the importing image and its
callers before falling back to the linker search directories for that
program or project library. When paths need to change, Easypp rewrites the
installed copies with `install_name_tool` and applies an ad hoc signature
with `codesign`.
The original SDK and build files stay unchanged. Two different libraries
that need the same installed filename stop the install. So does a shared
dylib whose import one caller finds in the SDK while another caller finds
it in the system or not at all, because rewriting that import would change
what both callers load.

Windows puts project DLLs beside the executables and their import libraries
in `lib/`. Easypp follows each executable or project DLL's linker search
order. It checks directories from `-L` and from paths to import libraries
or DLLs passed directly to the linker. For a `lib/` or `lib64/` directory,
it checks the sibling SDK `bin/` first. Compiler directories come last.
For dependencies of an external DLL, Easypp looks beside that DLL first.

Easypp skips candidates that are not Windows DLLs, have the wrong
architecture, or lack an imported symbol by name or ordinal. If it finds
files with the requested name but none pass these checks, installation
stops and reports the rejected paths and reasons. A missing DLL still
produces a warning.
If two selected DLLs have the same filename, Easypp installs one copy when
their contents match. Otherwise, it stops before writing the folder and
reports both paths.

On macOS and Windows, Easypp stages files before updating the destination.
If a file appears unexpectedly or its contents change during the update,
Easypp stops and tries to roll back. Before backing up or pruning a file,
and during rollback, Easypp checks both the identity and contents of each
file it inspected or published. It preserves local
edits and replacements, even if another checkout installed identical bytes,
and reports where to find the backups. Inspect that folder before retrying.
On Windows, the identity is the 128-bit file ID. Volumes without stable
file IDs, such as FAT and exFAT, are checked by contents only.
These hosts do not use the Linux crash recovery journal.
Uninstall leaves edited files in place and stops tracking them. A later
uninstall will leave those files alone even if their original contents
have been restored.

Check warnings for missing libraries before moving the folder. The host
supplies system libraries. macOS frameworks and plugins loaded by name at
runtime may need separate setup.

Use `easypp install --override` to update the folder, or `easypp uninstall`
from the original checkout to remove the installed files. If you moved
the folder, pass its current absolute path with `--prefix`. Uninstall keeps
edited files. On macOS and Windows Easypp stages the copies first and rolls
back replacements if publication fails or you interrupt it with Ctrl+C.

### Installed libraries

Both native and exported CMake installs include libraries from `src/libs/`.
They include a library from `src/thirdparty/` only when an installed program
or library depends on it, directly or transitively.
Both installers skip project libraries' top-level `private/` directories
and apply `exclude` to source headers in project and vendored libraries.

Public header files in `src/libs/<name>/` keep their layout under
`include/<name>/`, including for header-only libraries. A consumer can
include `<score/score.hpp>` from the installed include directory and link
with `-lscore` for a compiled library. Easypp installs `.h`, `.hh`, `.hpp`,
`.hxx`, `.h++`, and `.cuh` headers and `.inc`, `.inl`, `.ipp`, `.tcc`, and
`.tpp` fragments from these folders.

Each library has a pkg-config file in `lib/pkgconfig/`. All the libraries in
a project share one CMake package config in `lib/cmake/<project>/`. The
project directory supplies the CMake package name and namespace, with
non-alphanumeric characters replaced by underscores. A project named `hip`
that uses AMD HIP gets the CMake package name and namespace `hip_project`
because ROCm supplies `hip` and its targets. For a project named
`imagekit` with libraries `encode` and `decode`, use
`pkg-config --cflags --libs encode decode` or link the targets in CMake:

```cmake
find_package(imagekit CONFIG REQUIRED)
target_link_libraries(my_program PRIVATE imagekit::encode imagekit::decode)
```

For a custom prefix, add its `lib/pkgconfig` directory to `PKG_CONFIG_PATH`
or pass the prefix to CMake as `-DCMAKE_PREFIX_PATH=/path/to/prefix`.
The generated metadata uses paths relative to its install location, so it
works in a `DESTDIR` staging tree and after moving the installed prefix.

To publish a version, put an optional TOML file named `easypp.conf` in
the project root:

```toml
version = "1.2.3"
```

The version can have one to four numeric components. Both install paths
write it to pkg-config and to the CMake package version file. For example,
`find_package(imagekit 1.2.3 EXACT CONFIG REQUIRED)` selects that version.
Without a version, pkg-config uses `Version: 0` and CMake discovery is
unversioned. The source layout still determines the build targets.

### Linux installation and recovery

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
forcibly killed, the next install or uninstall in that prefix recovers the
interrupted transaction before proceeding. You can retry if recovery itself
is interrupted. These guarantees cover process termination. A power loss
can also discard filesystem writes that have yet to reach storage.

Install and uninstall commands that share a prefix take turns. You can
press Ctrl+C while waiting without interrupting the current installer.
On local Linux filesystems, `--prefix "$PWD"` at the project root reuses
the project lock.

On GPFS and Lustre, Easypp coordinates installers across nodes using a separate
`.easypp-install.lock` in the prefix. Leave it in place while an installer
is running or waiting. Easypp removes its lock when finished and can reclaim
it after an interrupted install. On GPFS the recovery journal records the filesystem
ID so another node can roll back a partial install even if its Linux device
number differs. Before upgrading a shared prefix, finish any pending recovery
on the original node and upgrade all writers together. Older releases use
a different lock. See the [Iris and Aion tests](compatibility.md#shared-gpfs-storage-on-december-19-2026).

If a destination changes while Easypp stages an upgrade, the install stops.
During rollback, Easypp checks the contents of published files against the
recovery journal, even if an edit preserved the file size and modification
time. Older journals lack this check. Rollback leaves edited new files in
place. If you edited a replacement, Easypp keeps both versions and reports
the location of the backup. Save the edits elsewhere, move the backup back
to the original path, then retry the command to finish recovery.

Run `easypp uninstall` from the original checkout to remove its installed
files without rebuilding. Each prefix records which checkout installed each
file. Uninstall preserves files that have changed since installation and
leaves the shared `launch.sh` in place. On upgrade, `easypp install --override`
also removes unchanged files from that checkout that are absent from the
new install. This includes libraries omitted by a change in `--linkage`.
Before committing removals, Easypp verifies the files it moved aside. If
it reports `changed during removal`, let the other writer finish, check
the restored file and retry the command.
Files from installations that predate this tracking can be removed manually
or registered by reinstalling with `--override`.

Lay out `data/` the same way as `share/`. For example, put desktop files
in `data/applications/`, AppStream metadata in `data/metainfo/`, icons
in `data/icons/hicolor/`, and application assets in `data/<application>/`.
Top-level desktop files, AppStream metadata, [GSettings schemas](desktop.md)
and KDE-style `<size>-apps-<name>.png` icons also go to their standard locations.

If system installation is blocked by permissions, easypp uses `~/easypp`
and writes an executable `~/easypp/launch.sh`. Run it directly when that
prefix has one program, or pass a program name and any arguments. The
launcher sets up the runtime environment and documents how to make the
installation visible to your shell and desktop session. An existing
easypp launcher with the same contents can be reused by other projects.
Installation directories must be real directories so file copies stay within
the selected prefix.

### Package staging

Set `DESTDIR` to an absolute staging directory and pass the package's final
prefix with `--prefix`.

```sh
DESTDIR="$PWD/package-root" easypp install --prefix /usr --release
```

In this example, the packager collects `package-root/usr/bin/`,
`package-root/usr/lib/`, `package-root/usr/include/`, and
`package-root/usr/share/`. The staging tree
contains the package files. Easypp's per-checkout installation manifest and
home launcher are reserved for regular installations. Use a fresh staging
directory for each package build so the package contains only current files.
With `DESTDIR` alone, Linux uses `/usr/local` inside the staging directory.
On macOS and Windows the staging directory itself is the default destination.
An explicit prefix is placed beneath it, omitting the drive letter on Windows.
Use the same workflow with `--target aarch64-linux-gnu` to stage
[cross-built programs and libraries](platforms.md#cross-compiling-for-linux-in-qemu).

For a regular installation into a specific directory, run
`easypp install --prefix "$HOME/.local"` with `DESTDIR` unset. Pass the same
prefix to `easypp uninstall`. An explicit prefix selects that directory
even when the default installer would fall back to `~/easypp`.

### Packages (experimental)

On Linux, `easypp package --release` installs the project into a temporary
staging directory and writes a `.tar.zst` archive with a `.sha256` file under
`build/packages`. Use `--format deb` or `--format zip` for the other formats,
and `--prefix` to replace the default `/usr`. With `--target`, the names of
`.tar.zst` and `.zip` files include the target triple.

[Project options](#project-options) that differ from their defaults become part of the file
name, as in `imagekit-1.2.3-ssl-ui-gtk.zip`, so you can keep several variants in one
directory. A `.deb` also lists them in its description. All variants of a `.deb` have the
same package name, so installing one replaces the other.

Use `--format easybuild` or `--format spack` to write a
[recipe for a cluster](hpc.md#recipes-for-easybuild-and-spack) with a source
archive instead.

This command is outside the 1.0 compatibility contract. Its options and the
package contents may change. A `.deb` does not yet declare the packages it
depends on, so install those separately. Without `--release`, the package
contains Debug programs with sanitizers.
