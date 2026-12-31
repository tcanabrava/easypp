# easypp-deps

Works out what a project needs from outside its own source tree. Given an
`#include`, it finds the library and flags. Given a `.ui`, `.proto` or `.y`
file, it plans the commands that turn it into code.

It focuses on

- **Libraries.** `system` maps headers to pkg-config packages or to libraries
  on the linker's search path. `cmake` reads the targets of installed CMake
  packages without running CMake.
- **Code generators.** `codegen` defines the steps, stages and output roles
  that all generators share, and locates their tools. `qt`, `kde`, `glib`,
  `gsettings`, `gettext`, `grammar` (Flex and Bison), `protobuf` and `soap`
  each recognize their own inputs. The `Input` trait names the tools, packages
  and headers of one input. The `Host` trait lets a native build and a CMake
  export share the same commands. `library_generator` reads the Lua scripts
  that installed libraries ship for their own file types.
- **Requirements.** `requirements` lists the headers and tools a project needs,
  for environments that supply them through modules.

Generators only describe their commands here.
[easypp-build](../build/README.md) runs them, tracks their outputs and removes
stale ones. Installing missing packages is the job of
[easypp-provision](../provision/README.md).

```sh
cargo test -p easypp-deps
cargo test --test cli libraries::
```

[Code map](../../CODEMAP.md) ·
[System dependencies](../../docs/build.md#system-dependencies) ·
[Headers that do not name their library](../../docs/header-providers.md) ·
[Qt, KDE and GLib](../../docs/desktop.md)
