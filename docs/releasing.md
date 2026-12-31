# Releasing easypp 0.1

[Documentation index](README.md)

## 0.1 support

Releases ship binaries for x86-64 and aarch64 Linux (musl), Apple silicon
macOS and x64 Windows. Linux is the supported host. macOS on Apple silicon
with Apple Clang and Windows x64 with MSYS2 UCRT64 GCC have experimental
support for the basic project workflow.
[Experimental host setup](development.md#experimental-macos-and-windows-support)

Qt, KDE Frameworks, GLib, HPC, CUDA, and embedded or cross-compiled builds
have their own toolchain requirements. Consult each feature's guide for
prerequisites and limitations. [Desktop](desktop.md) · [HPC and CUDA](hpc.md) · [Cross builds and firmware](platforms.md)

## Installing a release

Download the archive for your platform and its checksum from
[GitHub Releases](https://github.com/tcanabrava/easypp/releases), verify the
download and copy the binary to your user prefix. On x86-64 Linux:

```sh
sha256sum --check easypp-x86_64-unknown-linux-musl.sha256
tar -xzf easypp-x86_64-unknown-linux-musl.tar.gz
install -Dm755 easypp "$HOME/.local/bin/easypp"
```

With `~/.local/bin` on your `PATH`, run `easypp --version` and follow the
[getting-started guide](getting-started.md). Each archive contains the
binary and `LICENSE`.

For Homebrew, Arch Linux, Debian and RPM builds, see the
[package recipes](../packaging/README.md).

## Preparing a release

The binary and CI share the example catalog revision in
[catalog.rev](../catalog.rev). To adopt new examples, first make their
commit available in the official catalog, then run
`git -C ../easypp-examples rev-parse HEAD > catalog.rev` from the easypp
checkout. Review the change and commit it with the matching easypp code.
Local catalog tests use the sibling checkout or `EASYPP_EXAMPLES_DIR`.

Once the candidate is ready, tag the commit with the workspace version, for
example `v0.1.0`, and push the tag. The
[Release workflow](../.github/workflows/release.yml) creates a draft GitHub
release, builds the archives and checksums for each platform, and uploads
them to the draft. Only maintainers can see it. Download the archives, check
them, and then publish the release:

```sh
gh release download v0.1.0 --dir candidate
(cd candidate && sha256sum --check ./*.sha256)
gh release edit v0.1.0 --draft=false
```

If a build fails, the draft stays unpublished. Rerun the failed job, or fix the
problem and delete the draft and its tag before trying again.

To rehearse the builds without a tag, start the workflow by hand from the
Actions page. It builds every archive and uploads nothing. Pull requests that
change the workflow do the same.

To test a candidate locally on x86-64 Linux, build the binary, put it on
`PATH` and run the installed smoke checks:

```sh
cargo build --release --locked --target x86_64-unknown-linux-musl --bin easypp
export PATH="$PWD/target/x86_64-unknown-linux-musl/release:$PATH"
bash .github/scripts/installed-smoke.sh student
bash .github/scripts/installed-smoke.sh staging
bash .github/scripts/installed-smoke.sh grading
bash .github/scripts/installed-smoke.sh documentation
```

Once a previous release is available, check that the candidate can reuse its
checkout and upgrade and uninstall its installed files. Pass the previous and
candidate binaries to the upgrade smoke test.

```sh
bash .github/scripts/upgrade-smoke.sh /path/to/previous/easypp /path/to/candidate/easypp
```
