//! Library names suggested by the path of an installed header.

use super::normalize;
use std::path::Path;

/// Headers whose path does not name their library, with the packages and then
/// the libraries to try. A name ending in `/` stands for all headers below it.
///
/// This is a workaround. Each entry covers for a library that installs its
/// headers under an unrelated name, and can go away when that library keeps
/// them in a folder with its own name. docs/header-providers.md explains every
/// entry and what the library could change. Prefer a rule in [`names`] when the path
/// says enough, and keep both files in step.
const UGLY_KNOWN_PROVIDERS: &[(&str, &[&str])] = &[
    ("ares.h", &["libcares", "cares"]),
    ("bzlib.h", &["bzip2", "bz2"]),
    ("cblas.h", &["cblas", "openblas", "blas"]),
    ("gelf.h", &["libelf", "elf"]),
    (
        "gssapi/gssapi.h",
        &["gssapi", "krb5-gssapi", "heimdal-gssapi", "gssapi_krb5"],
    ),
    ("H5Cpp.h", &["hdf5_cpp"]),
    ("histedit.h", &["libedit", "edit"]),
    ("jpeglib.h", &["libjpeg", "jpeg"]),
    ("lz4frame.h", &["liblz4", "lz4"]),
    ("lz4hc.h", &["liblz4", "lz4"]),
    ("numaif.h", &["numa"]),
    ("pcre2.h", &["libpcre2-8", "pcre2-8"]),
    ("term.h", &["tinfo", "ncursesw", "ncurses"]),
    ("termcap.h", &["tinfo", "termcap", "ncursesw", "ncurses"]),
    ("tiffio.h", &["libtiff-4", "tiff"]),
    ("unistr.h", &["libunistring", "unistring"]),
    ("xf86drm.h", &["libdrm", "drm"]),
    ("xf86drmMode.h", &["libdrm", "drm"]),
    ("zdict.h", &["libzstd", "zstd"]),
    ("editline/readline.h", &["libedit", "edit"]),
    (
        "event2/bufferevent_ssl.h",
        &["libevent_openssl", "event_openssl"],
    ),
    ("event2/thread.h", &["libevent_pthreads", "event_pthreads"]),
    ("GL/freeglut.h", &["glut"]),
    ("GL/glx.h", &["gl", "GL"]),
    ("rdma/fabric.h", &["libfabric", "fabric"]),
    ("rdma/rdma_cma.h", &["librdmacm", "rdmacm"]),
    ("speex/speex_echo.h", &["speexdsp"]),
    ("speex/speex_jitter.h", &["speexdsp"]),
    ("speex/speex_preprocess.h", &["speexdsp"]),
    ("speex/speex_resampler.h", &["speexdsp"]),
    ("sys/acl.h", &["libacl", "acl"]),
    ("sys/capability.h", &["libcap", "cap"]),
    ("X11/Intrinsic.h", &["xt", "Xt"]),
    ("X11/Shell.h", &["xt", "Xt"]),
    ("X11/Xauth.h", &["xau", "Xau"]),
    ("X11/Xlib-xcb.h", &["x11-xcb", "X11-xcb"]),
    ("X11/extensions/scrnsaver.h", &["xscrnsaver", "Xss"]),
    ("X11/extensions/dpms.h", &["xext", "Xext"]),
    ("X11/extensions/shape.h", &["xext", "Xext"]),
    ("X11/extensions/sync.h", &["xext", "Xext"]),
    ("X11/extensions/Xdbe.h", &["xext", "Xext"]),
    ("X11/extensions/XShm.h", &["xext", "Xext"]),
    ("X11/extensions/XInput.h", &["xi", "Xi"]),
    ("X11/extensions/XInput2.h", &["xi", "Xi"]),
    ("X11/extensions/XKBrules.h", &["xkbfile"]),
    ("X11/extensions/record.h", &["xtst", "Xtst"]),
    ("X11/extensions/XTest.h", &["xtst", "Xtst"]),
    ("X11/extensions/xf86vmode.h", &["xxf86vm", "Xxf86vm"]),
    ("X11/extensions/Xvlib.h", &["xv", "Xv"]),
    ("X11/fonts/libxfont2.h", &["xfont2", "Xfont2"]),
    ("X11/Xaw/", &["xaw7", "Xaw"]),
    ("AL/", &["openal"]),
    ("CL/", &["OpenCL"]),
    ("elfutils/", &["libdw", "dw"]),
    ("GLES2/", &["glesv2", "GLESv2"]),
    ("GLES3/", &["glesv2", "GLESv2"]),
    ("infiniband/", &["libibverbs", "ibverbs"]),
    ("json/", &["jsoncpp"]),
    ("unicode/", &["icu-i18n", "icui18n"]),
];

pub(super) fn ugly_known_providers(include: &str) -> &'static [&'static str] {
    UGLY_KNOWN_PROVIDERS
        .iter()
        .find(|(header, _)| covers(header, include))
        .map_or(&[], |(_, names)| names)
}

fn covers(header: &str, include: &str) -> bool {
    header == include || header.ends_with('/') && include.starts_with(header)
}

/// Headers that can need more than the package that supplies them, with that
/// package and the others. This is a workaround too, explained in the same
/// document.
const UGLY_COMPANIONS: &[(&str, &str, &[&str])] = &[
    ("H5Cpp.h", "hdf5", &["hdf5_cpp"]),
    ("pcre2.h", "libpcre2-8", &["libpcre2-16", "libpcre2-32"]),
    ("CL/", "cuda", &["OpenCL"]),
    ("unicode/", "icu-i18n", &["icu-io", "icu-uc"]),
];

/// `package` can carry a version or variant, as in cuda-12.4 and hdf5-serial.
pub(super) fn ugly_companions(include: &str, package: &str) -> &'static [&'static str] {
    UGLY_COMPANIONS
        .iter()
        .find(|(header, name, _)| {
            covers(header, include)
                && package
                    .strip_prefix(name)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
        })
        .map_or(&[], |(_, _, names)| names)
}

/// Folders that several projects install into. The rest of the path names the
/// library, as in <X11/Xft/Xft.h> and <oneapi/tbb.h>. `sys` and `rdma` are not
/// here because the C library and the kernel own most of their headers.
const SHARED_FOLDERS: &[&str] = &["X11/extensions/", "X11/", "google/", "oneapi/", "security/"];

/// Names that the path of a header suggests, most specific first.
pub(super) fn names(path: &str) -> Vec<String> {
    if let Some((folder, rest)) = SHARED_FOLDERS
        .iter()
        .find_map(|folder| Some((folder, path.strip_prefix(folder)?)))
    {
        let mut names = names(rest);
        names.extend(folder.split('/').next().map(str::to_owned));
        return names;
    }
    let path = Path::new(path);
    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
        return Vec::new();
    };
    let folders = folders(path);
    let mut names = Vec::new();
    if folders.is_empty() {
        names.push(stem.to_owned());
        // <gif_lib.h> and <libpq-fe.h> start with the library's name.
        names.extend(
            stem.rmatch_indices(['_', '-'])
                .map(|(end, _)| stem[..end].to_owned())
                .filter(|name| name.len() > 2),
        );
    }
    // A bare file name (e.g. json.pc for <vendor/json.hpp>) is not evidence
    // of ownership. Neither is an inner folder: <spdlog/fmt/fmt.h> belongs to
    // spdlog. The first folder has to name the library.
    if let Some(folder) = folders.first() {
        // <GLFW/glfw3.h> and <xcb/xcb_cursor.h>
        if normalize(stem).starts_with(&normalize(folder)) {
            names.push(stem.to_owned());
        }
        // <SDL2/SDL_image.h> belongs to SDL2_image.
        let base = without_api_digits(folder);
        if base != *folder
            && let Some(rest) = stem.strip_prefix(base)
            && rest.starts_with(['_', '-'])
        {
            names.push(format!("{folder}{rest}"));
        }
        names.push((*folder).to_owned());
    }
    // <z3++.h> is the C++ interface of z3.
    names.extend(stem.strip_suffix("++").map(str::to_owned));
    let mut seen = std::collections::HashSet::new();
    names.retain(|name| seen.insert(name.clone()));
    names
}

fn folders(path: &Path) -> Vec<&str> {
    path.parent()
        .into_iter()
        .flat_map(Path::components)
        .filter_map(|part| part.as_os_str().to_str())
        .collect()
}

/// `event2` and `lzo2` carry an API version after the library's name.
pub(super) fn without_api_digits(name: &str) -> &str {
    name.trim_end_matches(|c: char| c.is_ascii_digit())
}

/// `prefix_module` for `<prefix/module.hpp>` or `<prefix/module/...>`, the
/// naming used by Boost (`libboost_json`) and Abseil (`libabsl_strings`).
pub(super) fn module_library(include: &str) -> Option<String> {
    let (prefix, module) = module_parts(include)?;
    Some(format!("{prefix}_{module}"))
}

pub(super) fn module_parts(include: &str) -> Option<(&str, &str)> {
    let mut parts = Path::new(include).components();
    let prefix = parts.next()?.as_os_str().to_str()?;
    let second = Path::new(parts.next()?.as_os_str());
    let module = second.file_stem()?.to_str()?;
    Some((prefix, module))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_paths_suggest_library_names() {
        for (path, expected) in [
            ("zlib.h", &["zlib"][..]),
            ("gif_lib.h", &["gif_lib", "gif"]),
            ("libpq-fe.h", &["libpq-fe", "libpq"]),
            ("fmt/fmt.h", &["fmt"]),
            ("SDL2/SDL.h", &["SDL2"]),
            ("SDL2/SDL_image.h", &["SDL2_image", "SDL2"]),
            ("GLFW/glfw3.h", &["glfw3", "GLFW"]),
            ("vendor/json.hpp", &["vendor"]),
            ("X11/xpm.h", &["xpm", "X11"]),
            ("X11/Xft/Xft.h", &["Xft", "X11"]),
            ("X11/extensions/Xrandr.h", &["Xrandr", "X11"]),
            ("security/pam_appl.h", &["pam_appl", "pam", "security"]),
            ("google/protobuf/any.h", &["protobuf", "google"]),
            ("spdlog/fmt/fmt.h", &["spdlog"]),
            ("z3++.h", &["z3++", "z3"]),
        ] {
            assert_eq!(names(path), expected, "{path}");
        }
        assert_eq!(
            module_library("boost/json.hpp").as_deref(),
            Some("boost_json")
        );
        assert_eq!(
            module_library("boost/program_options/variables_map.hpp").as_deref(),
            Some("boost_program_options")
        );
        assert_eq!(module_library("zlib.h"), None);
    }

    #[test]
    fn the_guide_explains_every_ugly_provider() {
        let guide = include_str!("../../../../docs/header-providers.md");
        for (header, names) in UGLY_KNOWN_PROVIDERS {
            let row = guide
                .lines()
                .find(|line| line.starts_with('|') && line.contains(&format!("`{header}`")))
                .unwrap_or_else(|| panic!("docs/header-providers.md lacks {header}"));
            assert!(row.contains(&format!("`{}`", names[0])), "{row}");
        }
        for name in UGLY_COMPANIONS.iter().flat_map(|(_, _, names)| *names) {
            assert!(guide.contains(&format!("`{name}`")), "{name}");
        }
        for line in guide.lines().filter(|line| line.starts_with("| `")) {
            for header in line.split('|').nth(1).unwrap().split(',') {
                let header = header.trim().trim_matches('`');
                assert!(
                    UGLY_KNOWN_PROVIDERS
                        .iter()
                        .any(|(known, _)| *known == header),
                    "docs/header-providers.md still lists {header}"
                );
            }
        }
    }
}
