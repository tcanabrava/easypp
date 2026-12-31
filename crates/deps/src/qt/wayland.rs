//! Generate client bindings for the qwayland-<protocol>.h includes in a component.

use crate::codegen::{self, Host, Package, Plan, Role, Tool, by_stem, has_extension};
use crate::system::System;
use easypp_core::layout;
use quick_xml::{Reader, events::Event};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Input {
    name: String,
    xml: PathBuf,
    qt_bindings: bool,
}

#[derive(Default)]
struct Protocol {
    name: String,
    defines: BTreeSet<String>,
    references: BTreeSet<String>,
}

pub(crate) fn discover(
    files: &[PathBuf],
    includes: &mut BTreeSet<String>,
    system: &System,
) -> Result<Vec<Input>, String> {
    let names: Vec<_> = includes
        .iter()
        .filter_map(|header| protocol_name(header))
        .map(str::to_owned)
        .collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let local = by_stem(files, "xml");
    let mut installed = None;
    let mut inputs = Vec::new();
    let mut defines = BTreeSet::new();
    let mut references = BTreeSet::new();
    for name in names {
        let header = format!("qwayland-{name}.h");
        let xml = match local.get(name.as_str()).map(Vec::as_slice) {
            Some([file]) => (*file).clone(),
            Some(_) => return Err(format!("multiple project XML files match <qwayland-{name}.h>")),
            None if system.has_header(&header) => continue,
            None => installed
                .get_or_insert_with(installed_protocols)
                .get(&name)
                .cloned()
                .ok_or_else(|| {
                    format!(
                        "<qwayland-{name}.h> needs {name}.xml. Add the protocol XML to the component or install it in a Wayland protocol package under XDG_DATA_DIRS."
                    )
                })?,
        };
        let protocol = read_protocol(&xml)?
            .ok_or_else(|| format!("{} is missing a Wayland protocol name", xml.display()))?;
        if protocol.name != name {
            return Err(format!(
                "{} declares protocol '{}', expected '{name}' for <qwayland-{name}.h>",
                xml.display(),
                protocol.name
            ));
        }
        includes.remove(&header);
        defines.extend(protocol.defines);
        references.extend(protocol.references);
        inputs.push(Input {
            name,
            xml,
            qt_bindings: true,
        });
    }
    if !references.is_subset(&defines) {
        let installed = installed.get_or_insert_with(installed_protocols);
        resolve_interfaces(
            local.values().flatten().copied(),
            installed,
            &mut inputs,
            defines,
            references,
        )?;
    }
    Ok(inputs)
}

fn resolve_interfaces<'a>(
    local: impl Iterator<Item = &'a PathBuf>,
    installed: &'a BTreeMap<String, PathBuf>,
    inputs: &mut Vec<Input>,
    mut defines: BTreeSet<String>,
    mut references: BTreeSet<String>,
) -> Result<(), String> {
    // libwayland-client already provides the core protocol's interface descriptors.
    if let Some(core) = installed.get("wayland")
        && let Some(protocol) = read_protocol(core)?
    {
        defines.extend(protocol.defines);
    }
    if references.is_subset(&defines) {
        return Ok(());
    }

    let protocols: Vec<_> = local
        .chain(installed.values())
        .filter_map(|path| {
            let protocol = read_protocol(path).ok().flatten()?;
            Some((path, protocol))
        })
        .collect();
    let mut providers = BTreeMap::new();
    for (path, protocol) in &protocols {
        for interface in &protocol.defines {
            // Project XML precedes XML provided by the system.
            providers.entry(interface).or_insert((*path, protocol));
        }
    }

    while let Some(interface) = references.difference(&defines).next() {
        let (path, protocol) = providers.get(interface).ok_or_else(|| {
            format!("Wayland interface '{interface}' is referenced but no protocol XML defines it")
        })?;
        if inputs.iter().any(|input| input.name == protocol.name) {
            return Err(format!(
                "multiple XML files declare Wayland protocol '{}'",
                protocol.name
            ));
        }
        defines.extend(protocol.defines.iter().cloned());
        references.extend(protocol.references.iter().cloned());
        inputs.push(Input {
            name: protocol.name.clone(),
            xml: (*path).clone(),
            qt_bindings: false,
        });
    }
    Ok(())
}

fn protocol_name(header: &str) -> Option<&str> {
    let name = header.strip_prefix("qwayland-")?.strip_suffix(".h")?;
    valid_protocol_name(name).then_some(name)
}

fn valid_protocol_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn read_protocol(file: &Path) -> Result<Option<Protocol>, String> {
    let mut reader =
        Reader::from_file(file).map_err(|error| format!("{}: {error}", file.display()))?;
    let mut buf = Vec::new();
    let mut protocol = Protocol::default();
    loop {
        let event = reader
            .read_event_into(&mut buf)
            .map_err(|error| format!("{}: {error}", file.display()))?;
        match event {
            Event::Start(node) | Event::Empty(node) => {
                let attribute = |key| -> Result<Option<String>, String> {
                    let value = node
                        .try_get_attribute(key)
                        .map_err(|error| format!("{}: {error}", file.display()))?;
                    value
                        .map(|attr| {
                            attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .map(|value| value.into_owned())
                        })
                        .transpose()
                        .map_err(|error| format!("{}: {error}", file.display()))
                };
                let tag = node.name();
                if protocol.name.is_empty() {
                    if tag.as_ref() != "protocol" {
                        return Ok(None);
                    }
                    let Some(name) = attribute("name")? else {
                        return Ok(None);
                    };
                    protocol.name = name.replace('_', "-");
                    if !valid_protocol_name(&protocol.name) {
                        return Err(format!(
                            "{} has an invalid Wayland protocol name",
                            file.display()
                        ));
                    }
                } else if tag.as_ref() == "interface"
                    && let Some(name) = attribute("name")?
                {
                    protocol.defines.insert(name);
                } else if tag.as_ref() == "arg"
                    && let Some(interface) = attribute("interface")?
                {
                    protocol.references.insert(interface);
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok((!protocol.name.is_empty()).then_some(protocol))
}

fn installed_protocols() -> BTreeMap<String, PathBuf> {
    let mut protocol_dirs: Vec<_> = ["wayland-scanner", "wayland-protocols"]
        .into_iter()
        .filter_map(|name| {
            let bytes = crate::system::pkg_variable(name, "pkgdatadir")?;
            let dir = std::str::from_utf8(&bytes).ok()?;
            (!dir.trim().is_empty()).then(|| PathBuf::from(dir.trim()))
        })
        .collect();
    let data_dirs = env::var_os("XDG_DATA_DIRS")
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    for data_dir in env::split_paths(&data_dirs).filter(|dir| dir.is_absolute()) {
        let mut dirs: Vec<_> = fs::read_dir(data_dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry.file_name().to_str().is_some_and(|name| {
                    name == "wayland"
                        || name.ends_with("-wayland-protocols")
                        || name == "wayland-protocols"
                })
            })
            .map(|entry| entry.path())
            .collect();
        dirs.sort();
        protocol_dirs.extend(dirs);
    }
    let mut protocols = BTreeMap::new();
    for dir in protocol_dirs {
        for xml in layout::walk(&dir) {
            if !has_extension(&xml, "xml") {
                continue;
            }
            if let Some(stem) = xml.file_stem().and_then(|stem| stem.to_str()) {
                protocols.entry(stem.to_owned()).or_insert(xml);
            }
        }
    }
    protocols
}

impl codegen::Input for Input {
    const TOOLS: &[Tool] = &[Tool::QtWaylandScanner, Tool::WaylandScanner];
    const PACKAGES: &[Package<'static>] = &[
        Package::Normalized("Qt6Core"),
        Package::Normalized("wayland-client"),
    ];
    const COUNTED: Option<&str> = Some("protocols");

    fn path(&self) -> &Path {
        &self.xml
    }
}

impl Input {
    /// `xml` is the protocol as the host finds it, which can be an installed file.
    pub fn plan(&self, plan: &mut Plan, dir: &Path, xml: &Path, host: &dyn Host) {
        let name = &self.name;
        let header = dir.join(format!("wayland-{name}-client-protocol.h"));
        let code = dir
            .join("wayland-protocols")
            .join(format!("wayland-{name}-protocol.c"));
        for (mode, output, role) in [
            ("client-header", header, Role::Other),
            ("private-code", code, Role::Source),
        ] {
            plan.push(
                host.step(Tool::WaylandScanner, xml, &output)
                    .role(role)
                    .args(["--include-core-only", mode])
                    .arg_input()
                    .arg(&output),
            );
        }
        if !self.qt_bindings {
            return;
        }
        for (mode, extension, role) in [
            ("client-header", "h", Role::Other),
            ("client-code", "cpp", Role::Source),
        ] {
            let output = dir.join(format!("qwayland-{name}.{extension}"));
            plan.push(
                host.step(Tool::QtWaylandScanner, xml, &output)
                    .role(role)
                    .arg(mode)
                    .arg_input()
                    .arg("--header-path=")
                    .capture_stdout(),
            );
        }
    }
}
