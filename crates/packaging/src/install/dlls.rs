//! The DLLs and Qt plugins that Windows programs load from their own folder.

use super::{add_file, for_each_binary};
use easypp_build::builder::{self, BuildPlan};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

type Files = BTreeMap<PathBuf, PathBuf>;

#[cfg(windows)]
pub(super) fn add_native(plan: &BuildPlan<'_>, files: &mut Files) -> Result<(), String> {
    use easypp_core::{process, source::Lang, toolchain};
    let mut compilers = Vec::new();
    for lang in [Lang::C, Lang::Cpp] {
        let driver = toolchain::host(lang);
        if let Some(path) = process::program_path(driver.program().as_ref())
            && let Some(bin) = path.parent()
        {
            compilers.push(bin.to_owned());
        }
    }
    let mut binaries = Vec::new();
    for_each_binary(plan, |path, flags| {
        let mut search = easypp_deps::system::dll_search_dirs(toolchain::link_flags());
        search.extend(easypp_deps::system::dll_search_dirs(flags));
        search.extend_from_slice(&compilers);
        binaries.push((path, search));
    });
    add_dlls(files, builder::runtime_dlls(&binaries)?)
}

fn add_dlls(files: &mut Files, dlls: Vec<PathBuf>) -> Result<(), String> {
    for dll in dlls {
        add_file(files, Path::new("bin").join(dll.file_name().unwrap()), dll)?;
    }
    Ok(())
}

/// Programs for MXE's shared targets need the DLLs of its SDK. Qt also loads
/// plugins that no program imports, and shows no window without the first one.
#[cfg(target_os = "linux")]
pub(super) fn add_mxe(plan: &BuildPlan<'_>, files: &mut Files) -> Result<(), String> {
    use easypp_core::{source::Lang, ui};
    let Some(target) = plan
        .options()
        .cross
        .as_ref()
        .filter(|target| target.uses_mxe_dlls())
    else {
        return Ok(());
    };
    let sdk = target.require_sysroot()?;
    let common = easypp_deps::system::dll_search_dirs(&target.link_flags(Lang::Cpp));
    let mut binaries = Vec::new();
    for_each_binary(plan, |path, flags| {
        let mut search = common.clone();
        search.extend(easypp_deps::system::dll_search_dirs(flags));
        search.push(sdk.join("bin"));
        binaries.push((path, search));
    });
    // A plugin can need further DLLs, and those can bring more plugins.
    let mut plugins = Files::new();
    let dlls = loop {
        let dlls = builder::cross_runtime_dlls(&binaries, &sdk.join("lib"))?;
        let known = plugins.len();
        for (destination, plugin) in qt_plugins(&dlls.files)? {
            if plugins.insert(destination, plugin.clone()).is_none() {
                let bin = target.mxe_qt().into_iter().map(|qt| qt.join("bin"));
                binaries.push((plugin, bin.chain([sdk.join("bin")]).collect()));
            }
        }
        if plugins.len() == known {
            break dlls;
        }
    };
    for warning in &dlls.warnings {
        ui::warn(warning);
    }
    if qt_module(&dlls.files, "qml").is_some() {
        ui::warn(
            "The QML modules that a program imports are not installed. Copy them from the qml folder of MXE's Qt.",
        );
    }
    for (destination, plugin) in plugins {
        add_file(files, destination, plugin)?;
    }
    add_dlls(files, dlls.files)
}

/// The folders of Qt's plugins, by the module that loads them.
#[cfg(target_os = "linux")]
const QT_PLUGINS: &[(&str, &[&str])] = &[
    ("gui", &["platforms", "imageformats", "iconengines"]),
    ("widgets", &["styles"]),
    ("network", &["tls", "networkinformation"]),
    ("sql", &["sqldrivers"]),
    ("printsupport", &["printsupport"]),
    ("multimedia", &["multimedia"]),
];

#[cfg(target_os = "linux")]
const QT_PLATFORM: &str = "qwindows.dll";

#[cfg(target_os = "linux")]
fn qt_module<'a>(dlls: &'a [PathBuf], module: &str) -> Option<&'a Path> {
    let name = format!("qt6{module}.dll");
    dlls.iter()
        .find(|dll| {
            dll.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(&name))
        })
        .map(PathBuf::as_path)
}

/// Plugins for the Qt modules among these DLLs. Those that use another Qt
/// module, such as the image format for PDF files, come only with that module.
#[cfg(target_os = "linux")]
fn qt_plugins(dlls: &[PathBuf]) -> Result<Files, String> {
    let mut plugins = Files::new();
    for (module, folders) in QT_PLUGINS {
        let Some(root) = qt_module(dlls, module).and_then(|dll| dll.parent()?.parent()) else {
            continue;
        };
        for folder in *folders {
            let dir = root.join("plugins").join(folder);
            let platform = *folder == "platforms";
            if platform && !dir.join(QT_PLATFORM).is_file() {
                return Err(format!(
                    "Qt programs need {}, which is missing",
                    dir.join(QT_PLATFORM).display()
                ));
            }
            let unreadable = |e| format!("cannot read {}: {e}", dir.display());
            let entries = match std::fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(unreadable(e)),
            };
            for entry in entries {
                let path = entry.map_err(unreadable)?.path();
                let name = path.file_name().unwrap();
                if path.extension().is_none_or(|ext| ext != "dll")
                    || platform && name != QT_PLATFORM
                {
                    continue;
                }
                let available = builder::dll_imports(&path)?.iter().all(|import| {
                    import
                        .strip_prefix("qt6")
                        .and_then(|name| name.strip_suffix(".dll"))
                        .is_none_or(|module| qt_module(dlls, module).is_some())
                });
                if available {
                    plugins.insert(Path::new("bin").join(folder).join(name), path);
                }
            }
        }
    }
    Ok(plugins)
}
