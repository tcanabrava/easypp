pub mod cluster;

use crate::{cond::Platform, options::Options, process, source::Lang};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::LazyLock;

static C: LazyLock<Result<Compiler, String>> = LazyLock::new(|| select("CC", "clang", "gcc"));
static CPP: LazyLock<Result<Compiler, String>> = LazyLock::new(|| select("CXX", "clang++", "g++"));
static CLANG: LazyLock<Compiler> = LazyLock::new(|| Compiler::new("clang"));
static CLANG_CPP: LazyLock<Compiler> = LazyLock::new(|| Compiler::new("clang++"));
static HIPCC: LazyLock<Compiler> = LazyLock::new(|| Compiler::new("hipcc"));
static NVCC: LazyLock<Compiler> = LazyLock::new(|| Compiler::new("nvcc"));
static FLAGS: LazyLock<Result<[Vec<String>; 4], String>> = LazyLock::new(|| {
    let read = |key| match std::env::var(key) {
        Ok(value) => shlex::split(&value).ok_or_else(|| format!("invalid quoting in {key}")),
        Err(std::env::VarError::NotPresent) => Ok(Vec::new()),
        Err(error) => Err(format!("cannot read {key}: {error}")),
    };
    Ok([
        read("CPPFLAGS")?,
        read("CFLAGS")?,
        read("CXXFLAGS")?,
        read("LDFLAGS")?,
    ])
});

#[derive(Debug)]
pub struct Compiler {
    program: String,
    args: Vec<String>,
}

impl Compiler {
    pub(crate) fn new(program: &str) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
        }
    }

    pub fn program(&self) -> &str {
        &self.program
    }

    pub fn args(&self) -> &[String] {
        &self.args
    }

    pub fn argv(&self) -> Vec<String> {
        std::iter::once(self.program.clone())
            .chain(self.args.iter().cloned())
            .collect()
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&self.args);
        command
    }

    pub(crate) fn target_args(&self, triple: &str) -> Vec<String> {
        if program_is_zig(self.program()) {
            return vec!["-target".into(), triple.to_owned()];
        }
        // A prefixed GNU driver already targets its own architecture and ABI.
        let name = std::path::Path::new(self.program())
            .file_name()
            .and_then(|s| s.to_str());
        if matches!(
            name.and_then(|n| n.strip_prefix(triple)),
            Some("-gcc" | "-g++")
        ) {
            return Vec::new();
        }
        vec![format!("--target={triple}")]
    }

    pub fn identity(&self) -> String {
        let program = process::program_identity(&self.program);
        if self.args.is_empty() {
            program
        } else {
            format!("{program} {:?}", self.args)
        }
    }

    pub fn environment_value(&self) -> String {
        if self.args.is_empty() {
            self.program.clone()
        } else {
            shlex::try_join(
                std::iter::once(self.program.as_str()).chain(self.args.iter().map(String::as_str)),
            )
            .expect("compiler arguments cannot contain NUL bytes")
        }
    }
}

impl fmt::Display for Compiler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.environment_value())
    }
}

fn select(variable: &str, clang: &str, gcc: &str) -> Result<Compiler, String> {
    let value = match std::env::var(variable) {
        Ok(value) if !value.is_empty() => value,
        Ok(_) | Err(std::env::VarError::NotPresent) => {
            let program = if process::in_path(clang) || !process::in_path(gcc) {
                clang
            } else {
                gcc
            };
            return Ok(Compiler::new(program));
        }
        Err(error) => return Err(format!("cannot read {variable}: {error}")),
    };
    // Keep an existing executable path intact, including spaces in its name.
    if std::path::Path::new(&value).is_file() || process::in_path(&value) {
        return Ok(Compiler::new(&value));
    }
    let mut command = shlex::split(&value)
        .ok_or_else(|| format!("invalid quoting in {variable}"))?
        .into_iter();
    let program = command
        .next()
        .filter(|word| !word.is_empty() && word != "$@")
        .ok_or_else(|| format!("{variable} needs a compiler executable"))?;
    let mut args: Vec<_> = command.collect();
    if args.last().is_some_and(|arg| arg == "$@") {
        args.pop();
    }
    if args.iter().any(|arg| arg == "$@") {
        return Err(format!("$@ is only supported at the end of {variable}"));
    }
    Ok(Compiler { program, args })
}

pub fn program_is_zig(program: &str) -> bool {
    std::path::Path::new(program)
        .file_stem()
        .unwrap_or_default()
        == "zig"
}

/// Whether the selected driver for `lang` is zig, which links only its own
/// UBSan and TSan runtimes.
pub fn is_zig(lang: Lang) -> bool {
    program_is_zig(host(lang).program())
}

pub fn host(lang: Lang) -> &'static Compiler {
    match lang {
        Lang::C => C.as_ref().unwrap_or(&CLANG),
        Lang::Cpp => CPP.as_ref().unwrap_or(&CLANG_CPP),
        Lang::Cuda => &NVCC,
        Lang::Hip => &HIPCC,
    }
}

/// Cross builds default to Clang unless the user selected a driver for this language.
pub fn cross_driver(lang: Lang) -> &'static Compiler {
    let (variable, fallback) = match lang {
        Lang::C => ("CC", &*CLANG),
        Lang::Cpp => ("CXX", &*CLANG_CPP),
        Lang::Cuda | Lang::Hip => return host(lang),
    };
    if std::env::var_os(variable).is_some_and(|value| !value.is_empty()) {
        host(lang)
    } else {
        fallback
    }
}

/// The system that builds without `--target` are for. `CXX` can name a cross
/// compiler, or pass a target triple to one.
pub fn host_platform() -> Platform {
    static HOST: LazyLock<Platform> = LazyLock::new(|| {
        let Ok(compiler) = CPP.as_ref() else {
            return Platform::HOST;
        };
        let flags = FLAGS.as_ref().map(|flags| [&flags[0], &flags[2]]);
        let args = compiler
            .args
            .iter()
            .chain(flags.into_iter().flatten().flatten());
        target_platform(&compiler.program, args)
    });
    *HOST
}

fn target_platform<'a>(program: &str, args: impl Iterator<Item = &'a String>) -> Platform {
    let mut triple = None;
    let mut args = args.map(String::as_str);
    while let Some(arg) = args.next() {
        if arg == "-target" || arg == "--target" {
            triple = args.next();
        } else if let Some(value) = arg.strip_prefix("--target=") {
            triple = Some(value);
        }
    }
    if let Some(triple) = triple {
        // Zig accepts "native", optionally with an ABI.
        return match Platform::named_in(triple) {
            None if triple.starts_with("native") => Platform::HOST,
            platform => platform.unwrap_or_default(),
        };
    }
    std::path::Path::new(program)
        .file_name()
        .and_then(|name| Platform::named_in(name.to_str()?))
        .unwrap_or(Platform::HOST)
}

pub fn driver(opts: &Options, lang: Lang) -> &Compiler {
    if let Some(target) = &opts.cross {
        target.driver(lang)
    } else {
        host(lang)
    }
}

pub fn validate_flags(opts: &Options) -> Result<(), String> {
    C.as_ref().map_err(Clone::clone)?;
    CPP.as_ref().map_err(Clone::clone)?;
    if opts.cross.is_none() {
        FLAGS.as_ref().map_err(Clone::clone)?;
    }
    Ok(())
}

/// C23, in the spelling that GCC before 14 and Clang before 18 also know.
pub const C_STD: &str = "-std=c2x";
/// C++23, in the spelling that Clang before 17 and Intel's compilers based on
/// it also know.
pub const CPP_STD: &str = "-std=c++2b";

fn language_flags(flags: &[Vec<String>; 4], lang: Lang) -> &[String] {
    &flags[if lang == Lang::C { 1 } else { 2 }]
}

pub fn compile_flags(lang: Lang) -> impl Iterator<Item = &'static String> {
    let flags = FLAGS.as_ref().expect("validated toolchain flags");
    flags[0].iter().chain(language_flags(flags, lang))
}

/// Driver arguments precede project roots. Environment and scoped flags follow them.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct IncludeDirs {
    pub driver: Vec<PathBuf>,
    pub flags: Vec<PathBuf>,
}

#[derive(Default)]
pub struct CompilerIncludes {
    pub common: IncludeDirs,
    pub by_lang: HashMap<Lang, IncludeDirs>,
}

impl CompilerIncludes {
    /// Expand response files once per discovery, including for HPC probes.
    pub fn new(opts: &Options) -> Self {
        let mut roots = Self::default();
        let host = opts
            .cross
            .is_none()
            .then(|| FLAGS.as_ref().expect("validated toolchain flags"));
        if let Some(host) = host {
            roots.common.flags = include_dirs(&host[0]);
        }
        for lang in [Lang::C, Lang::Cpp, Lang::Cuda, Lang::Hip] {
            let driver = include_dirs(driver(opts, lang).args());
            let mut flags = Vec::new();
            if let Some(host) = host.filter(|_| !matches!(lang, Lang::Cuda | Lang::Hip)) {
                flags.clone_from(&roots.common.flags);
                flags.extend(include_dirs(language_flags(host, lang)));
            }
            let dirs = IncludeDirs { driver, flags };
            if dirs != roots.common {
                roots.by_lang.insert(lang, dirs);
            }
        }
        roots
    }

    pub fn for_language(&self, lang: Option<Lang>) -> &IncludeDirs {
        lang.and_then(|lang| self.by_lang.get(&lang))
            .unwrap_or(&self.common)
    }
}

/// Preprocessor options used by discovery, build stamps, moc and CMake.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Flag {
    Include,
    System,
    Search,
    Framework,
    Header,
    Macros,
    Sysroot,
    Define,
    Undefine,
    Other,
}

impl Flag {
    pub fn is_directory(self) -> bool {
        matches!(
            self,
            Self::Include | Self::System | Self::Search | Self::Framework
        )
    }

    pub fn is_forced(self) -> bool {
        matches!(self, Self::Header | Self::Macros)
    }

    /// The value is absent when the option takes the next argument.
    pub fn parse(arg: &str) -> Option<(Self, Option<&str>)> {
        if arg.starts_with("--") {
            let (name, value) = arg
                .split_once('=')
                .map_or((arg, None), |(n, v)| (n, Some(v)));
            let kind = match name {
                "--include-directory" => Self::Include,
                "--include-directory-after" => Self::Search,
                "--include" => Self::Header,
                "--imacros" => Self::Macros,
                "--sysroot" => Self::Sysroot,
                "--define-macro" => Self::Define,
                "--undefine-macro" => Self::Undefine,
                _ => return None,
            };
            return Some((kind, value));
        }
        if matches!(arg, "-include-pch" | "-include-pth") {
            return None;
        }
        [
            ("-I", Self::Include),
            ("-isystem", Self::System),
            ("-iquote", Self::Search),
            ("-idirafter", Self::Search),
            ("-F", Self::Framework),
            ("-include", Self::Header),
            ("-imacros", Self::Macros),
            ("-isysroot", Self::Sysroot),
            ("-D", Self::Define),
            ("-U", Self::Undefine),
        ]
        .into_iter()
        .find_map(|(prefix, kind)| {
            let value = arg.strip_prefix(prefix)?;
            Some((kind, (!value.is_empty()).then_some(value)))
        })
    }
}

/// Read expanded options in order, consuming split values only once.
pub fn compile_args(flags: &[String]) -> impl Iterator<Item = (Flag, &str)> {
    let mut args = flags.iter().map(String::as_str);
    std::iter::from_fn(move || {
        let arg = args.next()?;
        match Flag::parse(arg) {
            Some((kind, value)) => Some((kind, value.or_else(|| args.next())?)),
            None => Some((Flag::Other, arg)),
        }
    })
}

/// The `-I` directories among compiler flags.
pub fn include_dirs(flags: &[String]) -> Vec<PathBuf> {
    compile_args(&expanded_compile_flags(flags))
        .filter(|(kind, path)| *kind == Flag::Include && !path.is_empty())
        .map(|(_, path)| PathBuf::from(path))
        .collect()
}

pub fn link_flags() -> &'static [String] {
    &FLAGS.as_ref().expect("validated toolchain flags")[3]
}

pub fn clang_cpp() -> bool {
    static CLANG: LazyLock<bool> = LazyLock::new(|| is_clang(host(Lang::Cpp)));
    *CLANG
}

pub fn clang_c() -> bool {
    static CLANG: LazyLock<bool> = LazyLock::new(|| is_clang(host(Lang::C)));
    *CLANG
}

/// An archiver that can index the link-time optimization objects of `lang`'s
/// GCC driver, or `None` for other compilers. Only GCC's own tool reads them.
pub fn gcc_lto_archiver(opts: &Options, lang: Lang) -> Option<String> {
    static CLANG_C: LazyLock<bool> = LazyLock::new(|| is_clang(host(Lang::C)));
    let compiler = driver(opts, lang);
    let clang = match lang {
        _ if opts.cross.is_some() => is_clang(compiler),
        Lang::C => *CLANG_C,
        _ => clang_cpp(),
    };
    if clang {
        return None;
    }
    // Keep a directory, target prefix or version: /opt/bin/g++-15 has
    // /opt/bin/gcc-ar-15.
    let program = std::path::Path::new(compiler.program());
    let sibling = program.file_name()?.to_str().and_then(|name| {
        let driver = if lang == Lang::C { "gcc" } else { "g++" };
        let start = name.rfind(driver)?;
        let name = format!("{}gcc-ar{}", &name[..start], &name[start + driver.len()..]);
        program
            .with_file_name(name)
            .into_os_string()
            .into_string()
            .ok()
    });
    sibling
        .into_iter()
        .chain(["gcc-ar".into(), "ar".into()])
        .find(|name| process::in_path(name))
}

fn is_clang(compiler: &Compiler) -> bool {
    (matches!(compiler.program(), "clang" | "clang++") && compiler.args().is_empty())
        || compiler
            .command()
            .arg("--version")
            .output()
            .is_ok_and(|output| {
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout)
                        .lines()
                        .next()
                        .is_some_and(|line| line.to_ascii_lowercase().contains("clang"))
            })
}

pub const HEADER_PROVIDERS: &str = "EASYPP_HEADER_PROVIDERS";
pub const ENV_FILE_ID: &str = "EASYPP_ENV_FILE_ID";

pub const NVCC_ENVIRONMENT: &[&str] = &["NVCC_CCBIN", "NVCC_PREPEND_FLAGS", "NVCC_APPEND_FLAGS"];

pub const HIPCC_ENVIRONMENT: &[&str] = &[
    "HIP_PATH",
    "ROCM_PATH",
    "HIP_PLATFORM",
    "HIP_CLANG_PATH",
    "HIP_DEVICE_LIB_PATH",
    "HIPCC_COMPILE_FLAGS_APPEND",
    "HCC_AMDGPU_TARGET",
    "AMDGPU_TARGETS",
];

/// GPU drivers add arguments internally, after a compiler cache sees the command.
pub fn gpu_environment(program: &std::ffi::OsStr) -> Option<(&'static str, &'static str)> {
    static CUDA: LazyLock<Option<String>> = LazyLock::new(|| driver_environment(NVCC_ENVIRONMENT));
    static HIP: LazyLock<Option<String>> = LazyLock::new(|| driver_environment(HIPCC_ENVIRONMENT));
    match std::path::Path::new(program).file_name()?.to_str()? {
        "nvcc" => Some(("nvcc", CUDA.as_deref()?)),
        "hipcc" => Some(("hipcc", HIP.as_deref()?)),
        _ => None,
    }
}

fn driver_environment(keys: &[&str]) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    let mut present = false;
    for &key in keys {
        if let Some(value) = std::env::var_os(key) {
            hash.update(key);
            hash.update(value.as_encoded_bytes());
            hash.update([0]);
            present = true;
        }
    }
    present.then(|| format!("{:x}", hash.finalize()))
}

pub const ENVIRONMENT_VARIABLES: &[&str] = &[
    HEADER_PROVIDERS,
    "LOADEDMODULES",
    "MODULEPATH",
    "CPATH",
    "C_INCLUDE_PATH",
    "CPLUS_INCLUDE_PATH",
    "LIBRARY_PATH",
    "LD_LIBRARY_PATH",
    "SDKROOT",
    "MACOSX_DEPLOYMENT_TARGET",
    "GCC_EXEC_PREFIX",
    "COMPILER_PATH",
    "PKG_CONFIG_PATH",
    "CMAKE_PREFIX_PATH",
    "PKG_CONFIG_LIBDIR",
    "PKG_CONFIG_SYSROOT_DIR",
    "CPPFLAGS",
    "CFLAGS",
    "CXXFLAGS",
    "LDFLAGS",
];

pub const SEARCH_PATHS: &[&str] = &[
    "CPATH",
    "C_INCLUDE_PATH",
    "CPLUS_INCLUDE_PATH",
    "LIBRARY_PATH",
    "LD_LIBRARY_PATH",
    "PKG_CONFIG_PATH",
    "CMAKE_PREFIX_PATH",
    "PKG_CONFIG_LIBDIR",
    "COMPILER_PATH",
];

/// Record missing or redirected directories. Discovery drops missing paths
/// and keeps only canonical names, so watching its results alone misses both.
pub fn resolved_search_paths() -> &'static BTreeMap<&'static str, Vec<Option<PathBuf>>> {
    static PATHS: LazyLock<BTreeMap<&str, Vec<Option<PathBuf>>>> = LazyLock::new(|| {
        let mut paths = BTreeMap::new();
        for &name in SEARCH_PATHS {
            let Some(value) = std::env::var_os(name) else {
                continue;
            };
            let mut changed = false;
            let resolved = std::env::split_paths(&value)
                .map(|path| {
                    let target = std::fs::canonicalize(&path).ok().filter(|p| p.is_dir());
                    changed |= target.as_ref() != Some(&path);
                    target
                })
                .collect();
            if changed {
                paths.insert(name, resolved);
            }
        }
        paths
    });
    &PATHS
}

/// Drivers, preprocessors and linkers expand @files without mentioning them in depfiles.
/// Hash their contents, including nested references, without recording flags.
pub fn response_files(
    args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
) -> BTreeMap<PathBuf, Option<String>> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    fn collect(arg: &str, pending: &mut Vec<PathBuf>) {
        let mut add = |value: &str| {
            if let Some(path) = value.strip_prefix('@').filter(|p| !p.is_empty()) {
                pending.push(PathBuf::from(path));
            }
        };
        if let Some(flags) = arg
            .strip_prefix("-Wl,")
            .or_else(|| arg.strip_prefix("-Wp,"))
        {
            flags.split(',').for_each(add);
        } else {
            add(arg);
        }
    }

    let mut pending = Vec::new();
    for arg in args {
        if let Some(value) = arg.as_ref().to_str() {
            collect(value, &mut pending);
        }
    }
    let mut files = BTreeMap::new();
    while let Some(path) = pending.pop() {
        if files.contains_key(&path) {
            continue;
        }
        let mut bytes = Vec::new();
        let digest = crate::generated::open_regular(&path)
            .and_then(|mut file| file.read_to_end(&mut bytes))
            .ok()
            .map(|_| format!("{:x}", Sha256::digest(&bytes)));
        if digest.is_some()
            && bytes.contains(&b'@')
            && let Some(nested) = shlex::split(&String::from_utf8_lossy(&bytes))
        {
            for arg in nested {
                collect(&arg, &mut pending);
            }
        }
        files.insert(path, digest);
    }
    files
}

/// Expose forwarded arguments for input discovery only. Keep the driver's
/// original arguments intact for execution and command stamps.
pub fn expanded_link_flags(flags: &[String]) -> std::borrow::Cow<'_, [String]> {
    expanded_flags(flags, "-Wl,", &["-Xlinker"])
}

/// Expand driver response files and options forwarded to the preprocessor or frontend.
pub fn expanded_compile_flags(flags: &[String]) -> std::borrow::Cow<'_, [String]> {
    expanded_flags(flags, "-Wp,", &["-Xpreprocessor", "-Xclang"])
}

fn expanded_flags<'a>(
    flags: &'a [String],
    prefix: &str,
    forward: &[&str],
) -> std::borrow::Cow<'a, [String]> {
    let forwarded = |arg: &str| {
        let name = arg.split_once('=').map_or(arg, |(name, _)| name);
        forward.contains(&name)
    };
    if !flags
        .iter()
        .any(|arg| arg.starts_with('@') || arg.starts_with(prefix) || forwarded(arg))
    {
        return std::borrow::Cow::Borrowed(flags);
    }

    let mut pending: Vec<_> = flags.iter().rev().cloned().collect();
    let mut seen = std::collections::BTreeSet::new();
    let mut expanded = Vec::new();
    while let Some(arg) = pending.pop() {
        if let Some(parts) = arg.strip_prefix(prefix) {
            pending.extend(parts.rsplit(',').map(str::to_owned));
        } else if let Some(path) = arg.strip_prefix('@').filter(|path| !path.is_empty()) {
            // An input only needs watching once, even in cyclic response files.
            let path = PathBuf::from(path);
            if seen.contains(&path) {
                continue;
            }
            if let Ok(file) = crate::generated::open_regular(&path)
                && let Ok(text) = std::io::read_to_string(file)
                && let Some(nested) = shlex::split(&text)
            {
                seen.insert(path);
                pending.extend(nested.into_iter().rev());
            } else {
                // Like the drivers, keep an unreadable @name as a literal
                // argument, such as -rpath @loader_path/../lib.
                expanded.push(arg);
            }
        } else if forwarded(&arg) {
            if let Some((_, value)) = arg.split_once('=') {
                expanded.push(value.to_owned());
            }
        } else {
            expanded.push(arg);
        }
    }
    std::borrow::Cow::Owned(expanded)
}

pub fn host_response_files() -> BTreeMap<PathBuf, Option<String>> {
    let drivers = [Lang::C, Lang::Cpp]
        .into_iter()
        .flat_map(|lang| host(lang).args());
    let flags = FLAGS.as_ref().ok().into_iter().flatten().flatten();
    response_files(drivers.chain(flags))
}

pub fn environment_identity() -> &'static str {
    static IDENTITY: LazyLock<String> = LazyLock::new(|| {
        let mut parts = Vec::new();
        for &variable in ENVIRONMENT_VARIABLES {
            let mut entry = format!("{variable}={:?}", std::env::var_os(variable));
            if let Some(paths) = resolved_search_paths().get(variable) {
                entry.push_str(&format!(" -> {paths:?}"));
            }
            parts.push(entry);
        }
        if let Some(cluster) = cluster::identity() {
            parts.push(format!("HPC={cluster}"));
        }
        if let Some(identity) = std::env::var_os(ENV_FILE_ID) {
            parts.push(format!("{ENV_FILE_ID}={identity:?}"));
        }
        parts.join("\n")
    });
    &IDENTITY
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_only_uses_include_directories_and_consumes_operands_once() {
        let args = [
            "--include",
            "-Ifile",
            "-isystem/sys",
            "-I",
            "inc",
            "--include-directory=dir",
            "--include-directory-after",
            "late",
            "-include-pch",
            "foo.pch",
            "-I",
        ]
        .map(str::to_owned);
        assert_eq!(include_dirs(&args), ["inc", "dir"].map(PathBuf::from));
        assert_eq!(compile_args(&args).next(), Some((Flag::Header, "-Ifile")));
        assert_eq!(Flag::parse("-include-pch"), None);
    }

    #[test]
    fn the_compiler_command_selects_the_platform() {
        for (command, platform) in [
            ("clang++", Platform::HOST),
            ("zig c++", Platform::HOST),
            ("zig c++ -target native-native-musl", Platform::HOST),
            ("zig c++ -target x86_64-windows-gnu", Platform::Windows),
            ("clang++ --target=arm64-apple-macos11", Platform::MacOs),
            ("/opt/x-tools/bin/x86_64-w64-mingw32-g++", Platform::Windows),
            ("/opt/arm-none-eabi/bin/clang++", Platform::HOST),
            ("arm-none-eabi-g++ -mthumb", Platform::Other),
            ("clang++ --target=riscv64-unknown-openbsd", Platform::Other),
        ] {
            let mut words = command.split(' ').map(str::to_owned);
            let program = words.next().unwrap();
            let args: Vec<_> = words.collect();
            assert_eq!(
                target_platform(&program, args.iter()),
                platform,
                "{command}"
            );
        }
    }
}
