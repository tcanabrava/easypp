# Project options

A plan for letting a project declare its choices, such as an optional D-Bus
dependency or a Qt or GTK interface. This is an exception to the
[1.0 feature freeze](docs/compatibility.md), because almost every program has choices.

**Status:** all steps are done on `feature/project-options`.

## What it looks like

```toml
[options]
ssl = false                               # a switch and its default
ui = ["qt", "gtk"]                        # pick exactly one, the first is the default
tls = { define = "OUR_TLS", default = true, about = "Encrypt connections" }

[options.crypto]
about = "Cryptography library"
default = "openssl"
choices.openssl = {}
choices.mbedtls = { define = "CRYPTO_BACKEND=2" }
```

```sh
easypp build --with ssl --with ui=gtk     # this command only, or --with ssl,ui=gtk
easypp build --without tls
easypp options                            # what exists, what is on, and why
easypp options ssl                        # what ssl adds and where it is used
easypp options ssl on                     # remembered for this project
easypp options ssl default                # forgotten again
```

A switch `ssl` defines `WITH_SSL=1` when it is on. The choice `ui=gtk` defines
`WITH_UI_GTK=1`. Nothing is defined for what is off, so `#ifdef` and `#if` both work.

## Principles

- **The code decides, the configuration names.** easypp reads the `#ifdef`s and
  includes, so a project does not repeat which libraries and packages an option needs.
- **No language.** There is no `if`, `else`, `and` or `or` in `easypp.conf`.
  Logic belongs in the code.
- **Nothing hidden.** Defaults are never saved. easypp prints the options that
  differ from their defaults, and `easypp options` says why each has its value.
- **Undeclared macros keep working as they do today.** easypp still links both
  sides of an `#ifdef HAVE_X` that it knows nothing about.

## Rules

- `define` replaces the name of the macro, for projects that move to easypp.
  `NAME=2` sets a value. `!NAME` defines it when the switch is off, for code
  that uses `NO_SSL`.
- Two options cannot set the same macro. The choices of one option can, with
  different values.
- An option's macro cannot also be set or unset by `[[compile]]`, `CPPFLAGS`,
  `CFLAGS` or `CXXFLAGS`. easypp would report a state that is not true.
- The command line wins over a saved choice, which wins over the default.

## Steps

Each step is tested and usable before the next one starts.

### 1. Declare and choose

- [x] `[options]` with switches, choices, `define`, `default` and `about`
- [x] `--with` and `--without`
- [x] Link only the libraries and packages of the selected side
- [x] Print the options that differ from their defaults
- [x] User documentation

### 2. Leave out what is not used

- [x] `paths` for programs, tests, plugins and standalone libraries of an option
- [x] Skip a library when everything that uses it is switched off. Limit this to
      declared options, so existing projects build the same libraries as before.
      A library that nothing uses is still built.
- [x] An error for active code that includes a header of a switched-off folder
- [x] Name the option when someone runs a program that is switched off
- [x] Say in one line what a build skipped
- [x] Follow module imports, `#include MACRO` and generated files as well
- [x] Show the options to `easypp/generate.py`, as `from easypp import options`

### 3. Remember and show

- [x] One command: `easypp options` lists, `easypp options NAME` explains, and
      `easypp options NAME on|off|CHOICE|default` remembers a value
- [x] Save the values in `build/options.toml`, one file per environment. The
      database cannot hold them: it does not exist on Windows, `--no-cache` and a
      second easypp skip it, and a damaged one is replaced. Each would build
      other options than the saved ones without a word.
- [x] Explain the value, its reason, the libraries and packages it adds and the
      files that use it
- [x] Warn about an option that no file uses, and about `WITH_*` macros that are
      not declared
- [x] Point out a test that keeps the library of a switched-off option in the build
- [x] Compile only the files that can see the macro when an option changes
- [x] Pass the selection to `easypp jobs submit`, which copies the project without
      its build folder

### 4. Everything else that reads a project

- [x] Options of dependencies: `net = { git = "...", with = ["ssl"] }`. A switch
      is on if anyone asks for it. Different choices are an error that names both.
      All code sees the same macros, so two options with one macro must agree.
- [x] `headers` in a choice, to pick between packages with the same header, such
      as OpenBLAS and the reference BLAS: `{ headers = { "cblas.h" = "openblas" } }`
- [x] CMake exports, packages and recipes, including what users of an installed
      library must define
- [x] An error for a package that defines the macro of an option with another value
- [x] Build reports and `--frozen`, which names the option that differs

### Not planned for 1.0

Packages of a package manager per choice, options that require other options,
an option of the project that turns on one of a dependency, and skipping libraries that are only used on another platform.

## Acceptance test

The `todo` project next to this checkout has a Qt or GTK interface and optional
D-Bus notifications. Both interfaces define the same function. Without options,
easypp links both and the program shows the Qt window even with `WITH_UI_GTK`.

| After step | What must work |
|---|---|
| 1 | `--with ui=gtk` shows the GTK window and links no Qt. `--with dbus` adds libsystemd |
| 2 | The same without `exclude`, on a machine that lacks the other toolkit |
| 3 | `easypp options ui gtk`, then plain `build`, `run` and `test` |
| 4 | The CMake export and a package of each variant |
