//! Qt D-Bus generation from introspection XML owned by a component.

use crate::codegen::{self, Host, Package, Plan, Role, Tool, by_stem};
use easypp_core::cond::Platform;
use easypp_core::source::{Lang, has_header_extension, include_target, include_tokens, is_header};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Input {
    xml: PathBuf,
    output: String,
    adaptor: Option<Adaptor>,
    types: Option<PathBuf>,
}

#[derive(Clone, Debug)]
struct Adaptor {
    class: String,
    header: PathBuf,
}

pub(crate) fn discover(
    base: &Path,
    files: &[PathBuf],
    platform: Platform,
) -> Result<Vec<Input>, String> {
    let dbus = base.join("dbus");
    let types = dbus.join("types.h");
    let types = files.contains(&types).then_some(types);
    let owned = files.iter().filter(|file| {
        file.strip_prefix(&dbus)
            .is_ok_and(|relative| relative.components().count() <= 2)
    });
    let schemas = by_stem(owned, "xml");
    if schemas.is_empty() {
        return Ok(Vec::new());
    }

    let mut inputs = BTreeMap::new();
    for source in files
        .iter()
        .filter(|source| Lang::of(source) == Some(Lang::Cpp) || is_header(source))
    {
        let text =
            fs::read_to_string(source).map_err(|error| format!("{}: {error}", source.display()))?;
        for token in include_tokens(&text, platform) {
            let (include, _) = include_target(&token);
            let Some(name) = include
                .strip_prefix("dbus/")
                .and_then(|name| name.strip_suffix(".h"))
            else {
                continue;
            };
            let (stem, needs_adaptor) = match name.strip_suffix("_adaptor") {
                Some(stem) => (stem, true),
                None => match name.strip_suffix("_proxy") {
                    Some(stem) => (stem, false),
                    None => continue,
                },
            };
            let Some(xmls) = schemas.get(stem) else {
                continue;
            };
            let [xml] = xmls.as_slice() else {
                return Err(format!(
                    "{}: multiple D-Bus XML files match {include}",
                    source.display()
                ));
            };
            if inputs.contains_key(name) {
                continue;
            }
            let adaptor = if needs_adaptor {
                let class = xml
                    .parent()
                    .filter(|dir| *dir != dbus)
                    .and_then(Path::file_name)
                    .and_then(|name| name.to_str())
                    .filter(|name| cpp_identifier(name))
                    .ok_or_else(|| {
                        format!(
                            "{}: put adaptor XML under dbus/<ParentClass>/",
                            xml.display()
                        )
                    })?;
                let headers: Vec<_> = files
                    .iter()
                    .filter(|path| {
                        has_header_extension(path)
                            && path.parent() == Some(base)
                            && path
                                .file_stem()
                                .and_then(|name| name.to_str())
                                .is_some_and(|name| name.eq_ignore_ascii_case(class))
                    })
                    .collect();
                let [header] = headers.as_slice() else {
                    return Err(format!(
                        "{}: expected one header for D-Bus adaptor parent {class} next to the dbus directory",
                        xml.display()
                    ));
                };
                Some(Adaptor {
                    class: class.into(),
                    header: (*header).clone(),
                })
            } else {
                None
            };
            inputs.insert(
                name.to_owned(),
                Input {
                    xml: (*xml).clone(),
                    output: name.into(),
                    adaptor,
                    types: types.clone(),
                },
            );
        }
    }
    Ok(inputs.into_values().collect())
}

pub(super) fn cpp_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == b'_')
        && bytes.all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
}

impl codegen::Input for Input {
    const TOOLS: &[Tool] = &[Tool::QDBusXml2Cpp, Tool::Moc];
    const PACKAGES: &[Package] = &[Package::Normalized("Qt6DBus")];
    const COUNTED: Option<&str> = Some("outputs");

    fn path(&self) -> &Path {
        &self.xml
    }

    fn imports(&self) -> Vec<&Path> {
        let parent = self.adaptor.iter().map(|adaptor| &adaptor.header);
        self.types
            .iter()
            .chain(parent)
            .map(PathBuf::as_path)
            .collect()
    }
}

impl Input {
    /// The bindings, and moc for the QObject class in their header, which the
    /// generated source includes itself.
    pub fn plan(&self, plan: &mut Plan, dir: &Path, host: &dyn Host) {
        let base = dir.join(&self.output);
        let header = dir.join(format!("{}.h", self.output));
        let source = dir.join(format!("{}.cpp", self.output));
        let mut step = host
            .step(Tool::QDBusXml2Cpp, &host.source(&self.xml), &source)
            .role(Role::Source)
            .also_writes(&header)
            .arg("-m");
        step = match &self.adaptor {
            Some(adaptor) => step.arg("-a").arg(base).arg("-l").arg(&adaptor.class),
            None => step.arg("-p").arg(base),
        };
        for include in codegen::Input::imports(self) {
            step = step
                .arg("-i")
                .arg(host.include(dir, include))
                .depends_on(host.source(include));
        }
        plan.push(step.arg_input());
        let moc = dir.join(format!("moc_{}.cpp", self.output));
        plan.steps.extend(host.moc(&header, moc));
    }
}
