# Writing a build plugin

[Selecting a plugin](build.md#build-plugins) · [CMake implementation](../plugins/easypp-build-cmake)

A plugin is an executable on `PATH`. A project that declares
`build = "internal"` runs `easypp-build-internal` with no arguments.
Use any language. The plugin owns configuration, compilation, installation
and any conversion to pkg-config metadata. Easypp owns source acquisition,
dependency ordering, caching and linking the consumer.

## Protocol 1

Read one UTF-8 JSON object from standard input. Check the protocol number
before starting work and ignore unknown request fields. The working directory
is the project root. A typical request looks like this.

```json
{
  "protocol": 1,
  "name": "solver",
  "source": "/project/build/debug/deps/solver/.tmp123/source",
  "build": "/project/build/debug/deps/solver/.tmp123/build",
  "prefix": "/project/build/debug/deps/solver/install-abc123",
  "prefixes": [],
  "profile": "debug",
  "linkage": "static",
  "cc": "clang",
  "cc_args": [],
  "cxx": "clang++",
  "cxx_args": [],
  "jobs": 4,
  "options": {"SOLVER_BUILD_TESTS": false}
}
```

* `name` is the project's dependency key. The installed package names may differ.
* `source` is a private copy. `build` is an empty directory for intermediate
  files. Both disappear when the plugin finishes. Easypp clears `DESTDIR`
  for the plugin to keep the application staging area separate.
  Install everything needed by consumers under `prefix`, including generated
  headers. Use the supplied absolute paths directly. Never infer them from
  the example.
* `prefixes` lists already prepared plugin installations. Easypp extends
  `PKG_CONFIG_PATH` for the process with these and any prepared manager
  and project metadata directories. Declare ordering requirements in the
  library's [easypp.conf](build.md#transitive-source-dependencies).
* `profile` is `debug` or `release`. `linkage` is `static` or `shared`.
  Each compiler is a program name or path with a separate array of initial
  arguments. Preserve argument boundaries when invoking tools. Use `jobs`
  as the parallelism limit.
* `options` contains the project's `build_options` as a JSON object.
  Validate the settings you support. Pass arguments directly to child
  processes without interpolating them into shell commands.

Write diagnostics and child process logs to standard error. On failure,
exit with a nonzero status. On success, exit with zero and write one JSON
object of at most 1 MiB to standard output.

```json
{"protocol": 1, "pkg_config": ["solver"]}
```

Install `solver.pc` under `lib/pkgconfig`, `lib64/pkgconfig` or
`share/pkgconfig` in the prefix. List every installed package by filename
without the `.pc` extension. Supply at least one package. Names start with
an ASCII letter or digit and may also contain `-`, `_`, `.` and `+`.
Managed packages must have unique names. Each file needs nonempty
`Name`, `Description` and `Version` fields. Ensure include and library paths
refer to the persistent installation. Versioned library links must resolve
to files inside the prefix. Directory links and special files are rejected.

For static archives, put private link dependencies in `Libs.private` or
`Requires.private`. Easypp asks pkg-config for these when it requests static
linkage. Give Linux shared libraries a SONAME and install the matching file
or symlink in the library directory. The package's `Libs` field can use
`-L${prefix}/lib -lanswer` or name the library directly with
`${prefix}/lib/libanswer.so`. A shared library can also find private
dependencies under its installation using a runtime path such as
`$ORIGIN/private`. This lets
[`easypp install`](build.md#installing-a-project) carry the required libraries
with the application.

Easypp validates the response and installed file list before publishing
the cache entry. A failed plugin cannot publish a pending `deps add` edit.
The build holds the project lock, so avoid invoking Easypp recursively
on the same project.
