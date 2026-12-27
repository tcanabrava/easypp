# easypp-provision

Puts third-party code on disk before anything looks for it. This crate
downloads or installs what a project declares, then reports where the
resulting pkg-config metadata lives.

It focuses on

- **Package managers.** `dependency` selects Conan, vcpkg, Spack or MXE from
  the project's manifest or `easypp.conf`, checks whether the installed
  packages are current, and installs them when allowed. `conan` holds the
  Conan specifics.
- **Source dependencies.** `dependency::sources` prepares the Git and local
  dependencies declared in `easypp.conf`, including transitive ones.
- **Git transport.** `git` fetches a single revision without needing a Git
  installation for remote repositories. The example catalog uses it too.

It does not decide which library a header needs. That is the job of
[easypp-deps](../deps/README.md), which reads the metadata prepared here and
re-exports these modules. Lmod and EasyBuild belong to
[easypp-hpc](../hpc/README.md).

```sh
cargo test -p easypp-provision
cargo test --test cli dependency_managers::
```

[Code map](../../CODEMAP.md) ·
[Dependency managers](../../docs/build.md#dependency-managers) ·
[Source dependencies](../../docs/build.md#git-and-local-source-dependencies)
