# Qt, KDE Frameworks, and GLib

[Documentation index](README.md)

- **Qt 6** (Qt 5 is not supported): `<QtWidgets/...>`, `<QtWidgets>` or a bare `<QPushButton>`
  links the right module, and pkg-config brings in the modules it needs (Core,
  Gui). Anything using Qt is compiled with `-fPIC`, which Qt requires. Code
  generation needs no setup either:
  - **moc**: a header with `Q_OBJECT`, `Q_GADGET` or `Q_NAMESPACE` gets
    `moc_<name>.cpp`, compiled into its library or program. A library with
    only such headers still produces a binary that clients must link.
    A `.cpp` with `Q_OBJECT` gets `<name>.moc`, for `#include "<name>.moc"`
    at its end. Within one component, give these sources distinct base
    names. Easypp reports both paths if they would write the same file.
    A source can also include the output for a header, as `"moc_<name>.cpp"` or
    `"folder/moc_<name>.cpp"`.
    The compiler's predefined macros are available to moc, so guards such
    as `#ifdef __linux__` work in these headers.
  - [Document Qt Test slots](build.md#test-documentation) with `easypp doc --tests`.
    Run the tests separately with `easypp test`.
  - **uic**: `form.ui` gives `ui_form.h`, generated before anything compiles.
    The headers that `ui_form.h` includes count as includes of the form, so the
    libraries of its widgets link without further setup. In Designer's **Promote to** dialog, enter a header file
    relative to the form, `library/widget.h` for a widget of a project library,
    or the header of an installed library.
  - **rcc** generates `qrc_res.cpp` from `res.qrc`. Editing a listed file
    regenerates the resource. Static builds link library resources into the
    programs that use them. With `--linkage shared`, the library itself carries
    its resources, including QML files. On Linux, installed CMake and pkg-config
    clients retain these libraries even when they use only inline functions.
  - **D-Bus**: put introspection XML under a library or executable's `dbus/`
    directory. Include `"dbus/example_proxy.h"` to generate a proxy from
    `dbus/example.xml`. For a typed adaptor, put the XML in
    `dbus/ParentClass/example.xml`, keep `parentclass.h` next to `dbus/`, and
    include `"dbus/example_adaptor.h"`. Both headers can come from the same
    XML file. easypp runs `qdbusxml2cpp` and moc and links Qt 6 D-Bus.
    If the XML names custom C++ types, put their declarations or includes in
    `dbus/types.h`. Every proxy and adaptor generated for the component
    includes that header.
    `easypp export-cmake` also generates proxies and typed adaptors.
  - **Wayland**: include `<qwayland-example-protocol.h>` to generate Qt
    client bindings for `example-protocol.xml`. Keep the XML inside the
    component or install it through a Wayland protocol package. Easypp also
    searches the Wayland protocol directories under `XDG_DATA_DIRS`.
    `wayland-scanner` and `qtwaylandscanner` generate and compile the C
    bindings and Qt wrappers. CMake exports run both generators and locate
    installed protocol XML using pkg-config and `XDG_DATA_DIRS` at configure time.
  - **QML**: a C++ executable directory containing `.qml` files gets an
    automatic resource bundle. For example, `src/bin/app/qml/Main.qml` is
    available at `qrc:/qml/Main.qml` to `QQmlApplicationEngine`. The bundle
    preserves relative paths and includes `.js`, `.mjs`, and `qmldir` files.
    Libraries use `qrc:/libs/<library>/` as their resource prefix. Use a
    `.qrc` for additional assets or custom aliases. Easypp skips QML files
    already listed in a `.qrc` when creating the automatic bundle. It ignores
    commented-out entries. CMake exports use the same resource URLs.
    See [the Qt QML example](https://github.com/tcanabrava/easypp-examples/tree/main/desktop/qt/qt-qml).
    For automatic C++ type registration, put a `module Your.Uri` declaration
    in the executable's or library's `qml/qmldir` and annotate C++ types in headers with
    `QML_ELEMENT` or `QML_NAMED_ELEMENT`. Easypp reads the version from
    `export 2.0` in `qmldir`, defaults to 1.0, and embeds the module under
    `qrc:/qt/qml/`. A library's registered types are
    available to programs that link it. `QML_FOREIGN` can expose types from a
    sibling library when the module includes that library's headers. Easypp
    passes the library's moc metadata and any installed metadata from linked
    Qt modules to the type registrar. `easypp export-cmake` supports named
    modules in executables and libraries, including QML files and type metadata.
    Programs can link an installed CMake library target to load its module.
    On Linux, the exported pkg-config metadata also retains module registration.
    For executable modules, `easypp lint` runs `qmllint`.
    See the [named module example](https://github.com/tcanabrava/easypp-examples/tree/main/desktop/qt/qt-qml-module).
    If a QML app fails to start because Qt reports a missing import,
    `easypp run` names the module and explains how to make it available.
  - **Shaders** in a component's `shaders/` directory compile with Qt Shader
    Tools (`qsb`). Easypp bundles `.vert`, `.frag`, and `.comp` sources as
    shader packs and rebuilds them when an included shader file changes. For
    example, `shaders/effects/tint.frag` is available at
    `qrc:/shaders/effects/tint.frag.qsb`. Named QML modules get their shader
    packs under `qrc:/qt/qml/<module path>/shaders/`. CMake exports compile
    the same shader packs and track both direct and nested includes.
  - **Translations** use `i18n/<locale>/<catalog>.ts` or `.po` within a library
    or executable directory. The Qt 6 Linguist tools compile and embed the catalogs.
    Qt loads an English catalog for plural forms and selects the preferred
    available translation at application startup. CMake exports use the same
    catalogs and loader. Shared libraries carry their translations, and programs
    built from the export embed translations from the static libraries they use.

  Generated files go to `build/<profile>/gen/`, which is on the include path of
  the component and of everything that uses it. The tools are found through
  pkg-config (`/usr/lib/qt6/moc` and so on), not PATH.
  Private headers such as `<QtGui/private/qtx11extras_p.h>` select the installed
  ones that match the public module's Qt version. The module name can be left
  out, as in `<private/qtx11extras_p.h>` and `<qpa/qplatformwindow.h>`.
- **KDE Frameworks 6**: most frameworks have no pkg-config file. Easypp reads
  the targets of their
  [CMake packages](build.md#libraries-that-only-ship-a-cmake-package) instead,
  without running CMake. `.kcfgc` files are discovered beside sources: their `File=`
  schema is passed to `kconfig_compiler_kf6`, generating `.h`/`.cpp` files before
  moc and compilation. `HeaderExtension=` can name another header extension.
  Schema/options edits and missing generated outputs trigger regeneration.
  Generated files stay under `build/<profile>/gen/`.
- **Runtime data**: put shared assets under `data/<application>/`.
  `easypp run` and `easypp debug` prepend the project's `data/` to `XDG_DATA_DIRS`.
  The [KMines example](https://github.com/tcanabrava/easypp-examples/tree/main/desktop/kf6/kmines/) uses these conventions.
- **GLib resources** use `glib-compile-resources` for each `.gresource.xml`
  manifest. Changes to listed files regenerate the C source. Native builds
  and [CMake exports](build.md#toolchain-and-development-commands) also
  detect a symlink redirected to an older asset. Static builds
  link that source directly into executables for startup registration.
  Shared libraries carry their own resources, including after installation.
  The [VTE example](https://github.com/tcanabrava/easypp-examples/tree/main/desktop/gtk/vte/) contains the
  upstream GTK 4 demo.
- **GtkBuilder**: a `.ui` file can name signal handlers and widget types of the
  program. On Linux, easypp exports the symbols of programs that link GTK, so
  GtkBuilder can find them. A handler must not be `static`.
- **GDBus**: name a D-Bus introspection file `weather.gdbus.xml` and put it in
  the program or library that owns the interface. Include `weather.gdbus.h`
  from C or C++. Easypp runs `gdbus-codegen`, compiles the generated C source,
  and links `gio-2.0`. Generation uses `--output-directory`, which requires
  `gdbus-codegen` from GLib 2.52 or later. Native builds and CMake exports both support generation.
  Library installations include the generated header.
  The [bus counter example](https://github.com/tcanabrava/easypp-examples/tree/main/desktop/gio/bus-counter/) has a
  service, a client and a test that needs no D-Bus session.
- **GSettings**: put `org.example.App.gschema.xml` in `data/`, or keep all
  schemas in `data/glib-2.0/schemas/`. Easypp runs `glib-compile-schemas`, and
  the programs that `easypp run`, `test` and `debug` start find the result. A
  broken schema fails the build. Tests keep their settings in memory, so they
  leave your own settings alone. Set `GSETTINGS_BACKEND` to use another backend.
  `.enums.xml` and `.gschema.override` files belong next to the schemas. If the
  project makes an `.enums.xml` file from C headers, run `glib-mkenums` yourself
  and keep the result in `data/`.

  `easypp install` puts the schemas in `share/glib-2.0/schemas` and updates the
  cache there, which all programs in the prefix share. Upgrading or
  uninstalling a project refreshes the cache when it removes schemas,
  even the project's last one. Easypp skips any `gschemas.compiled` file
  left in `data/glib-2.0/schemas/`. With `DESTDIR` and in packages the cache is left out,
  because Linux distributions build it when they install a package. CMake exports do
  the same.
