//! What Qt 6 projects need besides the generators in `qt.lua` and the other
//! scripts: the files that moc has to read, its flags, and Qt's own programs.
//! Qt 5 is not supported: its packages are ignored when resolving headers.
//!
//! Generated files go to `build/<profile>/gen/<component>/`, which is on the
//! include path of that component and of everything that uses it.

use crate::codegen::{Tool, find_tool};
use crate::scripted::MetaObjects;
use crate::system::SysDep;
use easypp_core::{
    cond::Known,
    cross,
    foreground::Foreground,
    source::{Lang, has_header_extension, include_target, include_tokens},
    ui,
};
use quick_xml::{Reader, events::Event};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{OnceLock, mpsc};
use std::time::Duration;

/// Qt tests run without a display and report Qt's own warnings. Without a
/// platform, Qt aborts before the first test function; without stderr
/// logging, it sends the reason to the system journal. Variables the user
/// set win, so `QT_QPA_PLATFORM=xcb easypp test` shows the windows.
pub const TEST_ENVIRONMENT: [(&str, &str); 2] = [
    ("QT_QPA_PLATFORM", "offscreen"),
    ("QT_FORCE_STDERR_LOGGING", "1"),
];

// The names that `qt.lua` gives to these files.
pub const QML_TYPEINFO: &str = "easypp.qmltypes";
pub const QML_METATYPES: &str = "easypp_metatypes.json";

/// Find the SDK's metatype directory relative to the Qt installation's registrar.
pub fn sdk_metatypes_directory(registrar: &Path) -> Option<PathBuf> {
    let tools = registrar.parent()?;
    let prefix = tools.parent()?;
    [
        tools.join("metatypes"),
        prefix.join("metatypes"),
        prefix.join("lib/metatypes"),
    ]
    .into_iter()
    .find(|dir| dir.is_dir())
}

#[derive(Debug, Clone)]
pub struct QmlResources {
    pub base: PathBuf,
    pub prefix: String,
    pub files: Vec<PathBuf>,
    pub module: Option<QmlModule>,
}

#[derive(Debug, Clone)]
pub struct QmlModule {
    pub uri: String,
    pub qmldir: PathBuf,
    pub version: (u8, u8),
}

/// The Qt modules' own metadata, for those that a QML module links.
pub fn sdk_metatypes(directory: &Path, link_flags: &[String]) -> Vec<PathBuf> {
    link_flags
        .iter()
        .filter_map(|flag| flag.strip_prefix("-lQt6"))
        .map(|module| directory.join(format!("qt6{}_metatypes.json", module.to_lowercase())))
        .filter(|file| file.is_file())
        .collect()
}

/// The files of a component that need moc: those in `moc`, which have a macro
/// such as Q_OBJECT, and headers whose moc output a source includes.
pub fn meta_objects(
    files: &[PathBuf],
    mut moc: Vec<PathBuf>,
    unresolved: &BTreeSet<String>,
    known: &Known,
) -> Result<Vec<MetaObjects>, String> {
    let mut included = included_moc_headers(files, &moc, unresolved, known)?;
    moc.extend(included.keys().cloned());
    moc.sort_unstable();
    moc.dedup();
    let named = |path| MetaObjects {
        included_as: included.remove(&path),
        path,
    };
    Ok(moc.into_iter().map(named).collect())
}

/// The folder and stem of the header behind `moc_a.cpp` or `private/moc_a.cpp`.
fn moc_header(include: &str) -> Option<(&Path, &str)> {
    let path = Path::new(include);
    let stem = path.file_name()?.to_str()?;
    let stem = stem.strip_prefix("moc_")?.strip_suffix(".cpp")?;
    let folder = path.parent()?;
    folder
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
        .then_some((folder, stem))
}

fn included_moc_headers(
    files: &[PathBuf],
    needs_moc: &[PathBuf],
    unresolved: &BTreeSet<String>,
    known: &Known,
) -> Result<HashMap<PathBuf, String>, String> {
    let mut included = HashMap::new();
    if !unresolved.iter().any(|name| moc_header(name).is_some()) {
        return Ok(included);
    }
    let headers: Vec<_> = files
        .iter()
        .filter(|input| has_header_extension(input))
        .collect();
    let mut outputs = HashMap::new();
    for source in files
        .iter()
        .filter(|path| Lang::of(path) == Some(Lang::Cpp))
    {
        let text = fs::read_to_string(source)
            .map_err(|error| format!("cannot read {}: {error}", source.display()))?;
        for token in include_tokens(&text, known) {
            let (include, _) = include_target(&token);
            let Some((folder, stem)) = moc_header(include).filter(|_| unresolved.contains(include))
            else {
                continue;
            };
            let mut candidates: Vec<_> = headers
                .iter()
                .copied()
                .filter(|header| {
                    header.file_stem().is_some_and(|name| name == stem)
                        && header.parent().is_some_and(|dir| dir.ends_with(folder))
                })
                .collect();
            // Another header can have the same name and nothing for moc.
            if candidates.iter().any(|header| needs_moc.contains(header)) {
                candidates.retain(|header| needs_moc.contains(header));
            }
            let header = match candidates[..] {
                [] => continue,
                [header] => header,
                _ => {
                    let beside = source.parent().map(|dir| dir.join(folder));
                    candidates
                        .into_iter()
                        .find(|header| header.parent() == beside.as_deref())
                        .ok_or_else(|| {
                            format!("{}: multiple moc headers match {include}", source.display())
                        })?
                }
            };
            if let Some(previous) = outputs.insert(include.to_owned(), header)
                && previous != header
            {
                return Err(format!(
                    "{} and {} both need the generated {include}",
                    previous.display(),
                    header.display()
                ));
            }
            included.insert(header.clone(), include.to_owned());
        }
    }
    Ok(included)
}

/// The tag of the first element in an XML file.
pub(crate) fn xml_root(path: &Path) -> Option<String> {
    let mut reader = Reader::from_file(path).ok()?;
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(root) | Event::Empty(root)) => {
                return Some(root.name().as_ref().to_owned());
            }
            Ok(Event::Eof) | Err(_) => return None,
            _ => buffer.clear(),
        }
    }
}

/// The header that uic generates for a Qt Designer form. Empty for other
/// `.ui` files, such as GTK's. None if uic is missing or rejects the form,
/// which the build reports when it runs uic itself.
pub fn form_header(form: &Path, target: Option<&cross::Target>) -> Option<String> {
    static UIC: OnceLock<Option<PathBuf>> = OnceLock::new();
    if xml_root(form).as_deref() != Some("ui") {
        return Some(String::new());
    }
    let uic = UIC.get_or_init(|| find_tool(Tool::Uic, target)).as_ref()?;
    let output = Command::new(uic).arg(form).output().ok()?;
    let header = String::from_utf8_lossy(&output.stdout).into_owned();
    output.status.success().then_some(header)
}

/// Only Qt 6 is supported.
pub fn is_qt(dep: &SysDep) -> bool {
    match dep {
        SysDep::Pkg(name) => name.starts_with("Qt6"),
        SysDep::CMake { qt, .. } => *qt,
        _ => false,
    }
}

pub(crate) fn private_module(name: &str) -> Option<&str> {
    name.strip_prefix("Qt6::")?.strip_suffix("Private")
}

/// Qt 5 packages are ignored entirely when resolving headers.
pub fn is_unsupported_package(name: &str) -> bool {
    name.starts_with("Qt5")
}

/// Forward Qt diagnostics as they arrive and explain unresolved runtime imports
/// if the application exits unsuccessfully.
pub fn run_qml(command: &mut Command) -> io::Result<ExitStatus> {
    if std::env::var_os("QT_FORCE_STDERR_LOGGING").is_none() {
        command.env("QT_FORCE_STDERR_LOGGING", "1");
    }
    let foreground = Foreground::start()?;
    let mut child = command.stderr(Stdio::piped()).spawn()?;
    let mut stderr = child.stderr.take().expect("piped stderr");
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut missing = std::collections::BTreeSet::new();
        let mut line = Vec::new();
        let mut buf = [0; 4096];
        loop {
            let n = match stderr.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            let _ = io::stderr().write_all(&buf[..n]);
            for segment in buf[..n].split_inclusive(|byte| *byte == b'\n') {
                if line.len() < 8192 {
                    line.extend_from_slice(segment);
                }
                if segment.ends_with(b"\n") {
                    if let Some(uri) = missing_import(&String::from_utf8_lossy(&line)) {
                        missing.insert(uri.to_owned());
                    }
                    line.clear();
                }
            }
        }
        if let Some(uri) = missing_import(&String::from_utf8_lossy(&line)) {
            missing.insert(uri.to_owned());
        }
        let _ = send.send(missing);
    });
    let status = foreground.wait(child)?;
    // A subprocess can inherit stderr and keep the pipe open after Qt exits.
    if let Ok(missing) = receive.recv_timeout(Duration::from_millis(100))
        && !status.success()
    {
        for uri in missing {
            ui::warn(&format!(
                "QML module '{uri}' was unavailable at runtime. Install the Qt 6 QML package that provides it, or add its import root to QML_IMPORT_PATH."
            ));
        }
    }
    Ok(status)
}

fn missing_import(line: &str) -> Option<&str> {
    let (_, tail) = line.split_once("module \"")?;
    let (uri, tail) = tail.split_once('"')?;
    let tail = match tail.strip_prefix(" version ") {
        Some(version) => version.trim_start_matches(|ch: char| ch.is_ascii_digit() || ch == '.'),
        None => tail,
    };
    (!uri.is_empty()
        && tail.starts_with(" is not installed")
        && uri
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_')))
    .then_some(uri)
}

/// A C++ identifier that no other component has.
pub fn component_identifier(gen_dir: &Path) -> String {
    gen_dir
        .to_string_lossy()
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The preprocessor flags among `compile_flags`, in the spelling moc accepts.
pub fn moc_flags(compile_flags: &[String]) -> Vec<String> {
    use easypp_core::toolchain::{Flag, compile_args};
    let mut out = Vec::new();
    for (kind, value) in compile_args(compile_flags) {
        match kind {
            Flag::Include | Flag::System | Flag::Search => out.push(format!("-I{value}")),
            Flag::Framework => out.push(format!("-F{value}")),
            Flag::Define => out.push(format!("-D{value}")),
            Flag::Undefine => out.push(format!("-U{value}")),
            Flag::Header | Flag::Macros => out.extend(["--include".into(), value.into()]),
            Flag::Other | Flag::Sysroot => {}
        }
    }
    out
}

/// A shader and the files it includes. The depfile of qsb can omit those that
/// another included file includes.
pub(crate) fn shader_files(source: &Path) -> Vec<PathBuf> {
    let mut pending = vec![source.to_owned()];
    let mut visited = BTreeSet::new();
    while let Some(path) = pending.pop() {
        let Ok(path) = path.canonicalize() else {
            continue;
        };
        if !visited.insert(path.clone()) {
            continue;
        }
        if let (Some(dir), Ok(text)) = (path.parent(), fs::read_to_string(&path)) {
            pending.extend(
                include_tokens(&text, &Known::default())
                    .iter()
                    .map(|token| dir.join(include_target(token).0)),
            );
        }
    }
    visited.into_iter().collect()
}

/// Files listed in Qt resource manifests.
pub(crate) fn resource_files(qrc: &Path) -> Vec<PathBuf> {
    let Ok(text) = fs::read_to_string(qrc) else {
        return Vec::new();
    };
    let base = qrc.parent().unwrap_or(Path::new("."));
    let mut out = Vec::new();
    let mut reader = Reader::from_str(&text);
    let mut path = None;
    // Only active <file> elements claim QML files. Leave manifest diagnostics to rcc.
    while let Ok(event) = reader.read_event() {
        match (event, &mut path) {
            (Event::Eof, _) => break,
            (Event::Start(tag), _) if tag.name().as_ref() == "file" => path = Some(String::new()),
            (Event::End(tag), Some(name)) if tag.name().as_ref() == "file" => {
                out.push(base.join(name));
                path = None;
            }
            (text @ (Event::Text(_) | Event::CData(_)), Some(name)) => name.push_str(&text),
            (Event::GeneralRef(entity), Some(name)) => {
                if let Some(value) = quick_xml::escape::resolve_xml_entity(&entity) {
                    name.push_str(value);
                } else if let Ok(Some(ch)) = entity.resolve_char_ref() {
                    name.push(ch);
                } else {
                    path = None;
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_paths_follow_xml_text_and_ignore_comments() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("assets.qrc");
        fs::write(
            &manifest,
            r#"<RCC><qresource>
                <!-- <file>unused.qml</file> -->
                <file alias="a>b">A &amp; B&#46;qml</file>
                <file><![CDATA[ data&more.txt ]]></file>
            </qresource></RCC>"#,
        )
        .unwrap();
        assert_eq!(
            resource_files(&manifest),
            ["A & B.qml", " data&more.txt "].map(|path| dir.path().join(path))
        );
    }

    #[test]
    fn reads_missing_qml_import_diagnostics() {
        assert_eq!(
            missing_import("qrc:/Main.qml:2:1: module \"QtQuick.Controls\" is not installed"),
            Some("QtQuick.Controls")
        );
        assert_eq!(
            missing_import("module \"QtQuick\" version 999.0 is not installed"),
            Some("QtQuick")
        );
        assert_eq!(
            missing_import("module \"QtQuick\" has no type called Window"),
            None
        );
    }

    #[test]
    fn converts_flags_for_moc() {
        let flags = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            moc_flags(&flags(&[
                "-isystem",
                "/q",
                "-DA=1",
                "-fPIC",
                "-Isrc/libs",
                "-UA",
                "-D",
                "B",
                "-include",
                "config.h",
                "--define-macro=WITH_QT",
                "--undefine-macro",
                "B",
                "-Fframework",
                "--imacros=build.h",
            ])),
            [
                "-I/q",
                "-DA=1",
                "-Isrc/libs",
                "-UA",
                "-DB",
                "--include",
                "config.h",
                "-DWITH_QT",
                "-UB",
                "-Fframework",
                "--include",
                "build.h",
            ]
        );
    }
}
