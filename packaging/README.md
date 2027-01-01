# Packaging easypp

Run these commands from the easypp checkout. The four recipes build the
CLI from source with Cargo.lock and install Bash, Fish and Zsh completions.
Use Rust 1.95 or newer, a C toolchain and access to crates.io or a populated
Cargo cache. Install a C++ compiler to build C++ projects with easypp.

Homebrew and Arch pin a pre-release snapshot of 0.1.0. Use the same revision
for the Debian and RPM examples below, or set `revision=HEAD` to test your
latest commit.

```sh
revision=515c6a5f6d85fbf7d1c4b4a7c653d92030582803
```

## Homebrew

Install the [formula](homebrew/easypp.rb) in a local tap. On macOS, install
the Xcode Command Line Tools first.

```sh
brew tap-new local/easypp
cp packaging/homebrew/easypp.rb "$(brew --repository local/easypp)/Formula/"
brew install local/easypp/easypp
brew test local/easypp/easypp
```

Use `brew install --HEAD local/easypp/easypp` to build upstream main instead.

## Arch Linux

With base-devel installed, run [makepkg](arch/PKGBUILD) as a regular user.
The package is written to the build directory unless you set `PKGDEST`.

```sh
build=$(mktemp -d)
cp packaging/arch/PKGBUILD "$build/"
(cd "$build" && makepkg -s)
echo "$build"
```

## Debian

Install build-essential, debhelper 13 or later, rustc and cargo. Build the
[binary package](debian/control) in a fresh source tree.

```sh
build=$(mktemp -d)
mkdir "$build/source"
git archive "$revision" | tar -x -C "$build/source"
cp -R packaging/debian "$build/source/"
(cd "$build/source" && dpkg-buildpackage -us -uc -b)
ls "$build"/easypp_*.deb
```

## RPM

Install rpm-build, rust, cargo and gcc. The [spec](rpm/easypp.spec) expects
the source archive to contain a top-level easypp-0.1.0 directory.

```sh
build=$(mktemp -d)
mkdir "$build/SOURCES"
git archive --prefix=easypp-0.1.0/ -o "$build/SOURCES/easypp-0.1.0.tar.gz" "$revision"
rpmbuild -bb --define "_topdir $build" packaging/rpm/easypp.spec
ls "$build"/RPMS/*/*.rpm
```

## Checking and updating packages

After installing a package, run `easypp --version` and
`bash .github/scripts/installed-smoke.sh student` from the checkout.

For a new release, update the version in the formula, PKGBUILD, Debian
changelog and RPM spec. Pin the formula and PKGBUILD to the release commit,
regenerate the Arch checksum with `makepkg -g`, and update the revision and
archive names above. Reset the package release numbers for a new upstream
version. Increment them when repackaging the same version.
