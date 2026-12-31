//! Target toolchains and optional SDKs, with QEMU user mode for Linux.
use crate::{cond::Platform, source::Lang, toolchain, ui};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

/// How to build modules for, and boot, a target architecture's Linux kernel.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kernel {
    /// Kbuild `ARCH=` value.
    pub arch: String,
    /// `include/config/auto.conf` line that confirms the kernel tree's architecture.
    pub config: String,
    /// Bootable image relative to the kernel build tree.
    pub image: String,
    /// QEMU system emulator and its board arguments.
    pub qemu: String,
    #[serde(default)]
    pub machine: Vec<String>,
    pub console: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Arch {
    #[serde(default)]
    aliases: Vec<String>,
    qemu: Option<String>,
    kernel: Option<Kernel>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    arch: BTreeMap<String, Arch>,
}

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    toml::from_str(include_str!("targets.toml")).expect("valid built-in target catalog")
});

fn arch_entry(arch: &str) -> Option<&'static Arch> {
    CATALOG.arch.get(arch).or_else(|| {
        CATALOG
            .arch
            .values()
            .find(|entry| entry.aliases.iter().any(|alias| alias == arch))
    })
}

/// A compiler target and its external SDK, if one is available.
#[derive(Debug)]
pub struct Target {
    pub triple: String,
    pub sysroot: Option<PathBuf>,
    pub mxe: Option<Mxe>,
}

#[derive(Debug)]
pub struct Mxe {
    /// Only an explicit MXE_ROOT authorizes building recipes in a checkout.
    pub checkout: Option<PathBuf>,
    pub pkg_config: PathBuf,
    cc: toolchain::Compiler,
    cxx: toolchain::Compiler,
}

impl Mxe {
    fn target(triple: &str, path: Option<PathBuf>) -> Result<Target, String> {
        let checkout = std::env::var_os("MXE_ROOT")
            .filter(|p| !p.is_empty())
            .map(|p| {
                Path::new(&p)
                    .canonicalize()
                    .map_err(|e| format!("cannot open MXE_ROOT: {e}"))
            })
            .transpose()?;
        let prefix = if let Some(path) = path {
            let sdk = path
                .canonicalize()
                .map_err(|e| format!("cannot open MXE sysroot: {e}"))?;
            if !sdk.ends_with(triple) || !sdk.is_dir() {
                return Err(format!(
                    "MXE --sysroot must point to the {triple} directory"
                ));
            }
            sdk.parent().unwrap().to_owned()
        } else if let Some(root) = &checkout {
            root.join("usr")
        } else {
            crate::process::executable_in_path(&format!("{triple}-gcc"))
                .and_then(|path| path.parent()?.parent().map(Path::to_owned))
                .ok_or_else(|| {
                    format!("set MXE_ROOT to an MXE checkout or put {triple}-gcc on PATH")
                })?
        };
        let bin = prefix.join("bin");
        let driver = |name| {
            toolchain::Compiler::new(&bin.join(format!("{triple}-{name}")).to_string_lossy())
        };
        let mxe = Self {
            checkout: checkout.filter(|dir| dir.join("usr") == prefix),
            pkg_config: bin.join(format!("{triple}-pkg-config")),
            cc: driver("gcc"),
            cxx: driver("g++"),
        };
        Ok(Target {
            sysroot: Some(prefix.join(triple)),
            triple: triple.into(),
            mxe: Some(mxe),
        })
    }
}

/// The ABI component of a triple, such as `msvc`, `gnu`, or `darwin`.
fn abi(triple: &str) -> &str {
    triple.rsplit('-').next().unwrap_or_default()
}

/// Clang has no `--sysroot` for the MSVC ABI, so a Windows SDK's header roots
/// are passed one by one. The CRT comes first so its headers win over any
/// copies inside the SDK.
const MSVC_INCLUDES: [&str; 5] = [
    "crt/include",
    "sdk/include/ucrt",
    "sdk/include/um",
    "sdk/include/shared",
    "sdk/include/winrt",
];

/// Library roots of a Windows SDK, joined with the architecture directory.
const MSVC_LIB_ROOTS: [&str; 3] = ["crt/lib", "sdk/lib/ucrt", "sdk/lib/um"];

/// The architecture directory names a Windows SDK may use for a triple.
/// `xwin splat` writes the canonical names unless asked to keep Microsoft's.
fn msvc_arch_names(triple: &str) -> &'static [&'static str] {
    match triple.split('-').next() {
        Some("x86_64") => &["x64", "x86_64"],
        Some("i686") => &["x86"],
        Some("aarch64") => &["arm64", "aarch64"],
        _ => &[],
    }
}

/// Whether a directory is a Windows SDK this target can build against.
fn is_windows_sdk(root: &Path, triple: &str) -> bool {
    MSVC_INCLUDES.iter().any(|dir| root.join(dir).is_dir())
        && msvc_arch_names(triple).iter().any(|arch| {
            MSVC_LIB_ROOTS
                .iter()
                .any(|lib| root.join(lib).join(arch).is_dir())
        })
}

/// An `xwin splat` output, which `xwin` writes into its cache directory.
fn xwin_splat(triple: &str) -> Option<PathBuf> {
    let cache = std::env::var_os("XWIN_CACHE_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache/xwin")))?;
    let splat = cache.join("splat");
    is_windows_sdk(&splat, triple).then_some(splat)
}

/// A basic spelling check only. The selected compiler validates the target
/// itself, so each toolchain family keeps its own target grammar; easypp
/// forwards the string unchanged.
fn validate_triple(triple: &str) -> Result<(), String> {
    let valid_chars = triple
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    let mut parts = triple.split('-');
    let arch = parts.next().unwrap_or_default();
    if !valid_chars || arch.is_empty() || parts.next().is_none() {
        return Err(format!(
            "unsupported target {triple:?}. Use a target triple such as aarch64-linux-gnu, x86_64-windows-gnu, or aarch64-apple-darwin."
        ));
    }
    Ok(())
}

/// A compiler resource directory often contains only built-in headers.
/// Use it as an SDK only when it also contains a libc and library layout.
fn compiler_sysroot(triple: &str) -> Option<PathBuf> {
    for lang in [Lang::C, Lang::Cpp] {
        let driver = toolchain::cross_driver(lang);
        let query = |flag: &str| {
            let out = driver
                .command()
                .args(driver.target_args(triple))
                .arg(flag)
                .output()
                .ok()?;
            let path = Path::new(std::str::from_utf8(&out.stdout).ok()?.trim());
            if !out.status.success() || !path.is_absolute() {
                return None;
            }
            path.canonicalize()
                .ok()
                .filter(|dir| dir.is_dir() && dir != Path::new("/"))
        };
        if let Some(root) = query("-print-sysroot") {
            return Some(root);
        }
        if let Some(resource) = query("-print-resource-dir") {
            for root in [resource.join(triple), resource.join("sysroot"), resource] {
                if (root.join("usr/include/stdlib.h").is_file()
                    || root.join("include/stdlib.h").is_file())
                    && ["lib", "lib64", "usr/lib", "usr/lib64"]
                        .iter()
                        .any(|dir| root.join(dir).is_dir())
                    && let Ok(root) = root.canonicalize()
                    && root != Path::new("/")
                {
                    return Some(root);
                }
            }
        }
    }
    None
}

impl Target {
    pub fn new(triple: String, path: Option<PathBuf>, kernel_build: bool) -> Result<Self, String> {
        validate_triple(&triple)?;
        if let Some((arch, linkage)) = triple.split_once("-w64-mingw32.")
            && matches!(arch, "i686" | "x86_64")
            && matches!(linkage, "static" | "shared")
        {
            return Mxe::target(&triple, path);
        }
        if abi(&triple) == "msvc" {
            for lang in [Lang::C, Lang::Cpp] {
                let driver = toolchain::cross_driver(lang);
                if toolchain::program_is_zig(driver.program()) {
                    return Err(format!(
                        "zig cannot provide the MSVC libc for {triple}. Build it with clang: CC=clang CXX=clang++ easypp build --target {triple}"
                    ));
                }
            }
        }
        let default = if abi(&triple) == "msvc" {
            xwin_splat(&triple)
        } else {
            let default = Path::new("/usr").join(&triple);
            default.is_dir().then_some(default)
        };
        let sysroot = if let Some(dir) = path.or(default) {
            let root = dir
                .canonicalize()
                .ok()
                .filter(|p| p.is_dir())
                .ok_or_else(|| {
                    format!(
                        "{triple} sysroot {} is unavailable. Pass --sysroot DIR.",
                        dir.display()
                    )
                })?;
            if root == Path::new("/") {
                return Err(format!(
                    "The {triple} sysroot must be a separate target directory. Pass --sysroot DIR."
                ));
            }
            if abi(&triple) == "msvc" && !is_windows_sdk(&root, &triple) {
                return Err(format!(
                    "{} is not a Windows SDK for {triple}. Run `xwin splat --output DIR` and pass it with --sysroot DIR, or provide crt/include and crt/lib/<architecture>.",
                    root.display()
                ));
            }
            Some(root)
        } else {
            compiler_sysroot(&triple)
        };
        if sysroot.is_none() && !kernel_build {
            let sdk_hint = if abi(&triple) == "msvc" {
                "Create one with `xwin splat --output DIR`. Clang and lld-link must be on PATH."
            } else {
                "Install the target SDK or pass --sysroot DIR if headers or libraries are missing."
            };
            ui::warn(&format!(
                "No external sysroot found for {triple}. Using compiler defaults. {sdk_hint}"
            ));
        }
        Ok(Self {
            triple,
            sysroot,
            mxe: None,
        })
    }

    pub fn description(&self) -> String {
        match &self.sysroot {
            Some(root) => format!("{} (sysroot {})", self.triple, root.display()),
            None => format!("{} (compiler defaults)", self.triple),
        }
    }

    /// Whether the target uses the Windows MSVC ABI and needs a Windows SDK.
    pub fn is_msvc(&self) -> bool {
        abi(&self.triple) == "msvc"
    }

    /// Whether MXE supplies the target's libraries as DLLs.
    pub fn uses_mxe_dlls(&self) -> bool {
        self.mxe.is_some() && self.triple.ends_with(".shared")
    }

    /// The folder where MXE installs Qt 6, which has its own `bin` and `lib`.
    pub fn mxe_qt(&self) -> Option<PathBuf> {
        self.mxe.as_ref()?;
        Some(self.sysroot.as_ref()?.join("qt6"))
    }

    /// The architecture component of the triple, such as `aarch64`.
    pub fn arch(&self) -> &str {
        self.triple.split('-').next().unwrap_or_default()
    }

    /// Kernel module support for architectures with a known QEMU board.
    pub fn kernel(&self) -> Option<&'static Kernel> {
        arch_entry(self.arch()).and_then(|entry| entry.kernel.as_ref())
    }

    /// QEMU user-mode emulator name for this architecture.
    fn qemu_user(&self) -> &str {
        arch_entry(self.arch())
            .and_then(|entry| entry.qemu.as_deref())
            .unwrap_or_else(|| self.arch())
    }

    /// Architectures with kernel-module support, for error messages.
    pub fn kernel_arches() -> Vec<&'static str> {
        CATALOG
            .arch
            .iter()
            .filter(|(_, entry)| entry.kernel.is_some())
            .map(|(name, _)| name.as_str())
            .collect()
    }

    pub fn require_sysroot(&self) -> Result<&Path, String> {
        self.sysroot.as_deref().ok_or_else(|| {
            format!(
                "Kernel tests need the {} Linux SDK. Install it or pass --sysroot DIR.",
                self.triple
            )
        })
    }

    pub fn driver(&self, lang: Lang) -> &toolchain::Compiler {
        match (&self.mxe, lang) {
            (Some(mxe), Lang::C) => &mxe.cc,
            (Some(mxe), Lang::Cpp) => &mxe.cxx,
            _ => toolchain::cross_driver(lang),
        }
    }

    pub fn flags(&self, lang: Lang) -> Vec<String> {
        let mut flags = self.driver(lang).target_args(&self.triple);
        if let Some(root) = &self.sysroot {
            if self.is_msvc() {
                flags.extend(
                    MSVC_INCLUDES
                        .iter()
                        .map(|dir| format!("-isystem{}", root.join(dir).display())),
                );
            } else {
                flags.push(format!("--sysroot={}", root.display()));
            }
        }
        flags
    }

    pub fn build_dir(&self) -> PathBuf {
        let mut hash = DefaultHasher::new();
        if let Some(root) = &self.sysroot {
            root.hash(&mut hash);
        }
        Path::new(crate::layout::BUILD_DIR)
            .join(&self.triple)
            .join(format!("{:016x}", hash.finish()))
    }

    fn lib_dirs(&self) -> Vec<PathBuf> {
        if self.is_msvc() {
            return msvc_arch_names(&self.triple)
                .iter()
                .flat_map(|arch| {
                    MSVC_LIB_ROOTS
                        .iter()
                        .map(move |lib| Path::new(lib).join(arch))
                })
                .collect();
        }
        [
            Path::new("lib").join(&self.triple),
            Path::new("usr/lib").join(&self.triple),
        ]
        .into_iter()
        .chain(["lib64", "usr/lib64", "lib", "usr/lib"].map(PathBuf::from))
        .collect()
    }

    pub fn pkg_config_dirs(&self) -> Vec<PathBuf> {
        let Some(root) = &self.sysroot else {
            return Vec::new();
        };
        let sdk = self
            .lib_dirs()
            .into_iter()
            .chain(["usr/share", "share"].map(PathBuf::from))
            .map(|dir| root.join(dir));
        // MXE's own pkg-config searches its Qt folder first too.
        self.mxe_qt()
            .map(|qt| qt.join("lib"))
            .into_iter()
            .chain(sdk)
            .map(|dir| dir.join("pkgconfig"))
            .collect()
    }

    pub fn link_flags(&self, lang: Lang) -> Vec<String> {
        let mut flags = self.flags(lang);
        if self.is_msvc() && !toolchain::is_zig(lang) {
            flags.push("-fuse-ld=lld-link".into());
        }
        // Zig applies --sysroot to absolute -L paths itself.
        if let Some(root) = &self.sysroot
            && !toolchain::is_zig(lang)
        {
            for dir in self
                .lib_dirs()
                .into_iter()
                .map(|dir| root.join(dir))
                .filter(|dir| dir.is_dir())
            {
                flags.push(format!("-L{}", dir.display()));
            }
        }
        flags
    }

    pub fn pkg_config(&self, dirs: &[PathBuf]) -> Command {
        if let Some(mxe) = &self.mxe {
            // MXE owns its search paths and adds --static for static SDKs.
            return Command::new(&mxe.pkg_config);
        }
        let mut command = Command::new("pkg-config");
        command
            .env_remove("PKG_CONFIG_PATH")
            .env(
                "PKG_CONFIG_LIBDIR",
                std::env::join_paths(dirs).unwrap_or_default(),
            )
            .env(
                "PKG_CONFIG_SYSROOT_DIR",
                self.sysroot.as_deref().unwrap_or(Path::new("")),
            );
        command
    }

    pub fn emulator(&self) -> Result<PathBuf, String> {
        if self.mxe.is_some() || self.is_msvc() {
            return Err(format!(
                "{} builds Windows executables. Run the .exe on Windows or with Wine.",
                self.triple
            ));
        }
        // QEMU's user-mode tools run only Linux programs.
        let system = match Platform::named_in(&self.triple) {
            Some(Platform::Windows) => Some("Windows"),
            Some(Platform::MacOs) => Some("macOS"),
            _ => None,
        };
        if let Some(system) = system {
            return Err(format!(
                "Easypp cannot run {} programs. Copy the program to {system} to run it.",
                self.triple
            ));
        }
        let qemu = format!("qemu-{}", self.qemu_user());
        [qemu.clone(), format!("{qemu}-static")]
            .iter()
            .find_map(|name| crate::process::find_in_path(name))
            .ok_or_else(|| {
                format!(
                    "{} programs need {qemu} on PATH. Install QEMU user-mode tools to run or test this target.",
                    self.triple
                )
            })
    }
}

pub fn command(target: Option<&Target>, exe: &Path) -> Result<Command, String> {
    match target {
        Some(target) => {
            let mut command = Command::new(target.emulator()?);
            if let Some(root) = &target.sysroot {
                command.arg("-L").arg(root);
            }
            command.arg(exe);
            Ok(command)
        }
        None => Ok(Command::new(exe)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn target(triple: &str) -> Target {
        Target {
            triple: triple.into(),
            sysroot: Some(PathBuf::from("/nonexistent")),
            mxe: None,
        }
    }

    #[test]
    fn accepts_well_spelled_triples() {
        for triple in [
            "aarch64-linux-gnu",
            "arm-linux-gnueabihf",
            "riscv64-unknown-linux-gnu",
            "x86_64-linux-musl",
            "x86_64-windows-gnu",
            "aarch64-apple-darwin",
        ] {
            assert!(validate_triple(triple).is_ok(), "{triple}");
        }
        for triple in ["", "aarch64", "x86_64-linux gnu", "../linux"] {
            assert!(validate_triple(triple).is_err(), "{triple}");
        }
    }

    #[test]
    fn maps_architectures_to_qemu_and_kernel() {
        assert_eq!(target("aarch64-linux-gnu").qemu_user(), "aarch64");
        assert_eq!(target("armv7l-linux-gnueabihf").qemu_user(), "arm");
        assert_eq!(target("i686-linux-gnu").qemu_user(), "i386");
        assert_eq!(target("powerpc64le-linux-gnu").qemu_user(), "ppc64le");
        assert_eq!(target("riscv64-linux-gnu").qemu_user(), "riscv64");
        assert_eq!(target("aarch64-linux-gnu").kernel().unwrap().arch, "arm64");
        assert_eq!(
            Target::kernel_arches(),
            ["aarch64", "arm", "riscv64", "x86_64"]
        );
        assert_eq!(target("arm-linux-gnueabihf").kernel().unwrap().arch, "arm");
        assert!(target("s390x-linux-gnu").kernel().is_none());
        assert_eq!(target("s390x-linux-gnu").qemu_user(), "s390x");
    }

    #[test]
    fn msvc_targets_use_sdk_headers_and_lld_link() {
        let msvc = target("x86_64-pc-windows-msvc");
        assert!(msvc.is_msvc());
        let flags = msvc.flags(Lang::Cpp);
        assert!(flags.contains(&"--target=x86_64-pc-windows-msvc".into()));
        assert!(
            flags
                .iter()
                .any(|flag| flag == "-isystem/nonexistent/crt/include"),
            "{flags:?}"
        );
        assert!(!flags.iter().any(|flag| flag.starts_with("--sysroot")));
        assert_eq!(
            msvc.link_flags(Lang::Cpp).last().unwrap(),
            "-fuse-ld=lld-link"
        );
        assert!(msvc.lib_dirs().contains(&Path::new("crt/lib").join("x64")));

        let gnu = target("x86_64-windows-gnu");
        assert!(!gnu.is_msvc());
        assert!(
            gnu.flags(Lang::C)
                .contains(&"--sysroot=/nonexistent".into())
        );
        assert!(
            !gnu.link_flags(Lang::C)
                .contains(&"-fuse-ld=lld-link".into())
        );
    }

    #[test]
    fn a_windows_sdk_is_recognised_by_its_headers_and_architecture() {
        let root = tempfile::tempdir().unwrap();
        let sdk = root.path().join("splat");
        fs::create_dir_all(sdk.join("crt/include")).unwrap();
        fs::create_dir_all(sdk.join("sdk/lib/um/x64")).unwrap();
        assert!(is_windows_sdk(&sdk, "x86_64-pc-windows-msvc"));
        // `xwin splat` writes either Microsoft's or the canonical name.
        fs::rename(sdk.join("sdk/lib/um/x64"), sdk.join("sdk/lib/um/x86_64")).unwrap();
        assert!(is_windows_sdk(&sdk, "x86_64-pc-windows-msvc"));
        assert!(!is_windows_sdk(&sdk, "aarch64-pc-windows-msvc"));
        assert!(!is_windows_sdk(root.path(), "x86_64-pc-windows-msvc"));
    }

    #[test]
    fn a_msvc_sysroot_without_a_windows_layout_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let error = Target::new(
            "x86_64-pc-windows-msvc".into(),
            Some(root.path().to_owned()),
            false,
        )
        .unwrap_err();
        assert!(error.contains("is not a Windows SDK"), "{error}");
        assert!(error.contains("xwin splat"), "{error}");
    }

    #[test]
    fn mxe_qt_metadata_comes_before_other_packages() {
        let sdk = tempfile::tempdir().unwrap();
        let mxe = |triple: &str| {
            let root = sdk.path().join(triple);
            fs::create_dir(&root).unwrap();
            let target = Target::new(triple.into(), Some(root), false).unwrap();
            assert_eq!(
                target.pkg_config_dirs()[0],
                target.sysroot.as_ref().unwrap().join("qt6/lib/pkgconfig")
            );
            target
        };
        assert!(mxe("x86_64-w64-mingw32.shared").uses_mxe_dlls());
        assert!(!mxe("x86_64-w64-mingw32.static").uses_mxe_dlls());
        let gnu = target("x86_64-w64-mingw32");
        assert!(gnu.mxe_qt().is_none() && !gnu.uses_mxe_dlls());
    }

    #[test]
    fn library_dirs_follow_the_triple() {
        let dirs = target("riscv64-linux-gnu").pkg_config_dirs();
        assert_eq!(
            dirs[1],
            Path::new("/nonexistent/usr/lib/riscv64-linux-gnu/pkgconfig")
        );
    }
}
