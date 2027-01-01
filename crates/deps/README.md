# easypp-deps

Works out what a project needs from outside its own source tree. Given an
`#include`, it finds the library and flags. Given a `.ui`, `.proto` or `.y`
file, it plans the commands that turn it into code.

It focuses on

- **Libraries.** `system` maps headers to pkg-config packages or to libraries
  on the linker's search path. `cmake` reads the targets of installed CMake
  packages without running CMake.
- **Code generators.** `codegen` defines the steps, their order and output roles
  that all generators share, and locates their tools. The `Host` trait lets a
  native build and a CMake export share the same commands. `scripted` runs the
  Lua scripts that describe the generators. Those of easypp are in
  [`assets/generators`](../../assets/generators): Flex and Bison
  (`grammar.lua`), GLib (`glib.lua`), gettext (`gettext.lua`), Protobuf and
  gRPC (`protobuf.lua`), Wayland (`wayland.lua`), KConfig (`kconfig.lua`), SOAP
  (`soap.lua`), moc, uic, rcc and QML (`qt.lua`), Qt D-Bus (`dbus.lua`), Qt
  translations (`translations.lua`) and Qt shaders (`shaders.lua`). Installed
  libraries can ship others.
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
