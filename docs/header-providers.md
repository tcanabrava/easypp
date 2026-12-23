# Headers that do not name their library

[Documentation index](README.md)

Easypp links a system library because a source file includes one of its headers. This
works best when the header's path names the library: `<curl/curl.h>` belongs to
`libcurl`. Some libraries install headers whose paths say nothing about them.
`<tiffio.h>` belongs to libtiff, and `<sys/capability.h>` to libcap.

For these, Easypp has a table called `UGLY_KNOWN_PROVIDERS` in
[`header_names.rs`](../crates/deps/src/system/header_names.rs). It is a workaround. It
covers only the libraries that someone noticed, and goes stale when a library
changes its headers. The proper fix belongs in the libraries, and this page lists what
each one could change.

## What Easypp reads from a path

The table is for headers that these rules miss. Each name is compared with pkg-config
packages, with and without `lib` in front, and then with library files.

| Rule | Example |
|---|---|
| The first folder | `<fmt/format.h>` → `fmt` |
| The file name, when there is no folder | `<zlib.h>` → `zlib` |
| The start of that file name, up to `_` or `-` | `<gif_lib.h>` → `gif` |
| The file name, when it starts with the folder's name | `<GLFW/glfw3.h>` → `glfw3` |
| Folder and file name together | `<xcb/sync.h>` → `xcb-sync`, `<brotli/decode.h>` → `libbrotlidec` |
| The folder without its API version, or the package without it | `<event2/event.h>` → `libevent`, `<lzo/lzo1x.h>` → `lzo2` |
| The rest of the path, in folders that many projects share (`X11`, `google`, `oneapi`, `security`) | `<X11/Xft/Xft.h>` → `xft` |
| The folder that holds the header, for packages with their own include folder | `<SDL_image.h>` in `SDL2/` → `SDL2_image` |
| The folder that a symbolic link points to | `<foo.h>` → `bar/foo.h` → `bar` |

Other inner folders do not count, because they often hold a copy of another library:
`<spdlog/fmt/fmt.h>` belongs to spdlog, not fmt. The `sys` and `rdma` folders are not
treated as shared, because the C library and the kernel own most of their headers.
`<sys/mount.h>` does not need libmount.

## What a library can change

Any one of these lets Easypp find the library without the table:

- Install the header in a folder named after the library or its pkg-config package, and
  leave a symbolic link at the old path. Existing `#include` lines keep working, and
  Easypp follows the link.
- Install the header in both places. Only sources that use the new path benefit, so the
  table entry has to stay for the old one.
- Install the header only in a private include folder, and name that folder in the
  `Cflags` of the `.pc` file. This breaks builds that do not use pkg-config.

The first is the best patch to send. The folder names below were tried with Easypp on
Arch Linux, with the table disabled, both through a link at the old path and by
including the header from the new folder.

| Headers | Package | Folder to install into | Project |
|---|---|---|---|
| `ares.h` | `libcares` | `cares/` | [c-ares](https://c-ares.org/) |
| `bzlib.h` | `bzip2` | `bzip2/` | [bzip2](https://sourceware.org/bzip2/) |
| `H5Cpp.h` | `hdf5_cpp` | `hdf5_cpp/` | [HDF5](https://www.hdfgroup.org/hdf5) |
| `histedit.h`, `editline/readline.h` | `libedit` | `libedit/` | [libedit](https://thrysoee.dk/editline/) |
| `jpeglib.h` | `libjpeg` | `jpeg/` | [libjpeg-turbo](https://libjpeg-turbo.org/) |
| `lz4frame.h`, `lz4hc.h` | `liblz4` | `lz4/` | [LZ4](https://lz4.github.io/lz4/) |
| `numaif.h` | `numa` | `numa/` | [numactl](https://github.com/numactl/numactl) |
| `tiffio.h` | `libtiff-4` | `tiff/` | [libtiff](http://www.simplesystems.org/libtiff/) |
| `zdict.h` | `libzstd` | `zstd/` | [Zstandard](https://facebook.github.io/zstd/) |
| `event2/bufferevent_ssl.h` | `libevent_openssl` | `event_openssl/` | [libevent](https://libevent.org/) |
| `event2/thread.h` | `libevent_pthreads` | `event_pthreads/` | [libevent](https://libevent.org/) |
| `GL/freeglut.h` | `glut` | `glut/` | [FreeGLUT](https://freeglut.sourceforge.net/) |
| `GL/glx.h` | `gl` | None, see below | [libglvnd](https://gitlab.freedesktop.org/glvnd/libglvnd) |
| `GLES2/`, `GLES3/` | `glesv2` | `glesv2/` | [libglvnd](https://gitlab.freedesktop.org/glvnd/libglvnd) |
| `rdma/fabric.h` | `libfabric` | `fabric/` | [libfabric](https://ofiwg.github.io/libfabric/) |
| `rdma/rdma_cma.h` | `librdmacm` | `rdmacm/` | [rdma-core](https://github.com/linux-rdma/rdma-core) |
| `infiniband/` | `libibverbs` | `ibverbs/` | [rdma-core](https://github.com/linux-rdma/rdma-core) |
| `speex/speex_echo.h`, `speex/speex_jitter.h`, `speex/speex_preprocess.h`, `speex/speex_resampler.h` | `speexdsp` | `speexdsp/` | [SpeexDSP](https://www.speex.org/) |
| `sys/acl.h` | `libacl` | `acl/` | [acl](https://savannah.nongnu.org/projects/acl) |
| `sys/capability.h` | `libcap` | `cap/` | [libcap](https://sites.google.com/site/fullycapable/) |
| `X11/Intrinsic.h`, `X11/Shell.h` | `xt` | `Xt/` | [X.Org](https://xorg.freedesktop.org/) libXt |
| `X11/Xauth.h` | `xau` | `Xau/` | [X.Org](https://xorg.freedesktop.org/) libXau |
| `X11/Xlib-xcb.h` | `x11-xcb` | `X11-xcb/` | [X.Org](https://xorg.freedesktop.org/) libX11 |
| `X11/extensions/scrnsaver.h` | `xscrnsaver` | `xscrnsaver/` | [X.Org](https://xorg.freedesktop.org/) libXScrnSaver |
| `X11/extensions/sync.h` | `xext` | `Xext/` | [X.Org](https://xorg.freedesktop.org/) libXext |
| `AL/` | `openal` | `openal/` | [OpenAL Soft](https://github.com/kcat/openal-soft) |
| `CL/` | `OpenCL` | `OpenCL/` | [OpenCL headers](https://github.com/KhronosGroup/OpenCL-Headers) |
| `json/` | `jsoncpp` | `jsoncpp/` | [JsonCpp](https://github.com/open-source-parsers/jsoncpp) |
| `unicode/` | `icu-i18n` | `icu-i18n/` | [ICU](https://icu.unicode.org) |

A few need more than a new folder:

- `<GL/glx.h>` has a matching `glx` package, but that package links only the GLX
  functions. Programs that include this header also call OpenGL, so Easypp picks `gl`.
- The `AL`, `CL`, `GLES2` and `GLES3` paths come from the Khronos and OpenAL
  specifications, and other vendors install them too. A link at the old path is the only
  realistic change.
- ICU installs the headers of three libraries in `unicode/`, and nothing in them says
  which is which. Its `icu-i18n` package does not bring in the others, so a second table,
  `UGLY_COMPANIONS`, adds `icu-uc` and `icu-io`. On Linux the linker drops the unused
  ones. A folder for each library, or public `Requires` lines in the `.pc` files, would
  make this unnecessary.

## Changing the table

Before adding an entry, check whether a rule in `names` could cover the header instead.
Add a row here in the same change: a unit test compares this page with the table.

Remove an entry once the library's fixed release is old enough that supported
distributions ship it. Until then, one header can go without the table on a new system
and still need it on an old one. In a project that includes the header, `easypp info
--explain` shows the package that Easypp picked and the reason. Increase
`SCHEMA_VERSION` in [`cache.rs`](../crates/build/src/cache.rs) after any change, so that
projects do not reuse old answers.

If the header is only in your project's dependencies, set
[`EASYPP_HEADER_PROVIDERS`](build.md#system-dependencies) instead.
