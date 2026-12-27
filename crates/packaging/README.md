# easypp-packaging

Hands a finished project to someone else, whether they use easypp or not.

It focuses on

- **Installation.** `install` copies programs, libraries, headers and data into
  a prefix and can uninstall them again. Linux installs are transactions that
  recover after an interruption. macOS and Windows installs create a folder
  that can be moved.
- **CMake export.** `export_cmake` writes a CMake build for the discovered
  targets.
- **Packages and recipes, on Linux.** `package` builds `.tar.zst`, `.zip` and
  `.deb` files from a staged installation. `write_recipes` creates EasyBuild
  and Spack recipes with a source archive.

Installation and CMake export share the library metadata in `package.rs`, so
both describe the same headers, flags and dependencies to a client. Change it
there instead of in one of the outputs.

Installing the packages that a project depends on is a different job, done by
[easypp-provision](../provision/README.md).

```sh
cargo test -p easypp-packaging
cargo test --test cli install::
cargo test --test cli package::
```

[Code map](../../CODEMAP.md) ·
[Installing a project](../../docs/build.md#installing-a-project) ·
[Recipes for EasyBuild and Spack](../../docs/hpc.md#recipes-for-easybuild-and-spack)
