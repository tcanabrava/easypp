//! Discover local SOAP client bindings from includes and WSDL files.

use crate::codegen::Package::{self, ExactOrCMake};
use crate::codegen::{self, Host, Plan, Role, Stage, Step, Tool, by_stem};
use easypp_core::project_config::{SoapBackend, SoapBinding, header_name};
use easypp_core::source::Lang;
use quick_xml::{Reader, events::Event};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const KD_CLIENT: &str = "KDSoap::kdsoap";
pub const KD_SERVER: &str = "KDSoap::kdsoap-server";
pub const KD_CMAKE_PACKAGE: &str = "KDSoap CONFIG NAMES KDSoap-qt6 KDSoap-Qt6 KDSoap";
pub const OUTPUT_DIR: &str = "soap";
pub const GSOAP_C: &str = "gsoap";
/// The C runtime header needs `locale_t`, and generated C headers contain empty structs.
pub const GSOAP_C_FLAGS: [&str; 2] = ["-D_GNU_SOURCE", "-Wno-pedantic"];

#[derive(Clone, Debug)]
pub struct Input {
    wsdl: PathBuf,
    imports: Vec<PathBuf>,
    backend: Backend,
}

#[derive(Clone, Debug)]
enum Backend {
    Kdsoap {
        header: String,
        server: bool,
    },
    Gsoap {
        c: bool,
        proxies: Vec<String>,
        maps: Vec<String>,
        alias: Option<String>,
    },
}

impl Backend {
    fn headers(&self) -> Vec<&str> {
        match self {
            Self::Kdsoap { header, .. } => vec![header],
            Self::Gsoap {
                proxies,
                maps,
                alias,
                ..
            } => ["soapH.h", "soapStub.h"]
                .into_iter()
                .chain(proxies.iter().chain(maps).chain(alias).map(String::as_str))
                .collect(),
        }
    }
}

pub(crate) fn discover(
    component: &Path,
    files: &[PathBuf],
    includes: &mut BTreeSet<String>,
    settings: &[SoapBinding],
) -> Result<Vec<Input>, String> {
    let schemas = by_stem(files, "wsdl");
    let bindings: Vec<_> = settings
        .iter()
        .filter(|entry| {
            entry
                .component
                .as_deref()
                .map_or_else(|| files.contains(&entry.wsdl), |p| p == component)
        })
        .collect();
    if schemas.is_empty() && bindings.is_empty() {
        return Ok(Vec::new());
    }
    let context = || {
        format!(
            "{}: set wsdl, backend and header in [[soap]] in easypp.conf",
            component.display()
        )
    };
    let kd_server = includes.iter().any(|header| {
        header.starts_with("KDSoapServer/") || header.starts_with("KDSoapServerObjectInterface")
    });
    let mut selected = BTreeMap::new();
    for binding in bindings {
        let kind = match binding.backend {
            SoapBackend::Kdsoap => Backend::Kdsoap {
                header: binding.header.clone().unwrap_or_else(|| {
                    format!(
                        "wsdl_{}.h",
                        binding.wsdl.file_stem().unwrap().to_string_lossy()
                    )
                }),
                server: kd_server,
            },
            SoapBackend::Gsoap => gsoap(files, includes, binding.header.clone())?,
        };
        if selected.insert(binding.wsdl.clone(), kind).is_some() {
            return Err(format!(
                "{}: SOAP WSDL {} is configured twice",
                component.display(),
                binding.wsdl.display()
            ));
        }
    }
    let explicit = !selected.is_empty();
    for header in includes.iter().filter(|header| header_name(header)) {
        let Some(stem) = header
            .strip_prefix("wsdl_")
            .and_then(|s| s.strip_suffix(".h"))
        else {
            continue;
        };
        let Some(paths) = schemas.get(stem) else {
            continue;
        };
        if selected.values().any(
            |backend| matches!(backend, Backend::Kdsoap { header: name, .. } if name == header),
        ) {
            continue;
        }
        let [path] = paths.as_slice() else {
            return Err(format!("multiple WSDLs match {header}. {}", context()));
        };
        if selected.contains_key(*path) {
            return Err(format!(
                "{header} conflicts with the configured output for {}",
                path.display()
            ));
        }
        selected.insert(
            path.to_path_buf(),
            Backend::Kdsoap {
                header: header.clone(),
                server: kd_server,
            },
        );
    }
    let has_gsoap = selected
        .values()
        .any(|backend| matches!(backend, Backend::Gsoap { .. }));
    if !has_gsoap && includes.iter().any(|h| is_gsoap_header(h)) {
        let candidates: Vec<_> = schemas
            .values()
            .flatten()
            .filter(|p| !selected.contains_key(**p))
            .collect();
        let [wsdl] = candidates.as_slice() else {
            return Err(format!(
                "cannot choose a WSDL for the gSOAP headers. {}",
                context()
            ));
        };
        selected.insert(wsdl.to_path_buf(), gsoap(files, includes, None)?);
    }
    if !explicit
        && selected.is_empty()
        && schemas
            .keys()
            .any(|stem| includes.contains(&format!("{stem}.h")))
    {
        return Err(format!("ambiguous SOAP header. {}", context()));
    }
    if selected
        .values()
        .filter(|g| matches!(g, Backend::Gsoap { .. }))
        .count()
        > 1
    {
        return Err(format!(
            "{}: gSOAP client bindings share generated symbols. Select one WSDL per component",
            component.display()
        ));
    }
    let mut headers = BTreeSet::new();
    let mut inputs = Vec::new();
    for (wsdl, backend) in selected {
        for header in backend.headers() {
            if !header_name(header) && !namespace_map(header) {
                return Err(format!(
                    "{}: invalid SOAP output filename {header:?}",
                    wsdl.display()
                ));
            }
            if !headers.insert(header.to_owned()) {
                return Err(format!(
                    "{}: multiple SOAP bindings generate {header}",
                    component.display()
                ));
            }
            if files
                .iter()
                .any(|p| p.file_name().is_some_and(|name| name == header))
            {
                return Err(format!(
                    "{}: {header} already exists in the component",
                    wsdl.display()
                ));
            }
            includes.remove(header);
        }
        if let Backend::Gsoap { .. } = backend {
            includes.remove("stdsoap2.h");
            includes.remove("gsoap/stdsoap2.h");
        }
        let imports = schema_imports(&wsdl)?;
        inputs.push(Input {
            wsdl,
            imports,
            backend,
        });
    }
    Ok(inputs)
}

fn namespace_map(include: &str) -> bool {
    include
        .strip_suffix(".nsmap")
        .is_some_and(|stem| header_name(&format!("{stem}.h")))
}

fn is_proxy(include: &str) -> bool {
    header_name(include) && include.starts_with("soap") && include.ends_with("Proxy.h")
}

fn is_gsoap_header(include: &str) -> bool {
    matches!(include, "soapH.h" | "soapStub.h") || is_proxy(include)
}

fn gsoap(
    files: &[PathBuf],
    includes: &BTreeSet<String>,
    header: Option<String>,
) -> Result<Backend, String> {
    let c = files.iter().any(|p| Lang::of(p) == Some(Lang::C))
        && !files.iter().any(|p| Lang::of(p) == Some(Lang::Cpp));
    let proxies: Vec<_> = includes
        .iter()
        .chain(&header)
        .filter(|h| is_proxy(h))
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if c && !proxies.is_empty() {
        return Err("gSOAP Proxy.h needs C++; include soapH.h for the C client API".into());
    }
    let maps = includes
        .iter()
        .filter(|header| namespace_map(header))
        .cloned()
        .collect();
    let alias = header.filter(|header| !is_gsoap_header(header));
    Ok(Backend::Gsoap {
        c,
        proxies,
        maps,
        alias,
    })
}

fn schema_imports(wsdl: &Path) -> Result<Vec<PathBuf>, String> {
    let root = std::env::current_dir()
        .map_err(|e| e.to_string())?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let mut pending = vec![wsdl.to_path_buf()];
    let mut seen = BTreeSet::new();
    while let Some(path) = pending.pop() {
        let real = path
            .canonicalize()
            .map_err(|e| format!("cannot resolve SOAP schema {}: {e}", path.display()))?;
        let file = real
            .strip_prefix(&root)
            .map_err(|_| format!("SOAP schema {} is outside the project", path.display()))?;
        if !seen.insert(file.to_path_buf()) {
            continue;
        }
        let text = fs::read_to_string(&path)
            .map_err(|e| format!("cannot read SOAP schema {}: {e}", path.display()))?;
        let error = |e| format!("{}: malformed SOAP schema: {e}", path.display());
        let mut reader = Reader::from_str(&text);
        loop {
            match reader.read_event().map_err(|e| error(e.to_string()))? {
                Event::Start(tag) | Event::Empty(tag)
                    if matches!(
                        tag.local_name().as_ref(),
                        "import" | "include" | "redefine" | "override"
                    ) =>
                {
                    for attr in tag.attributes() {
                        let attr = attr.map_err(|e| error(e.to_string()))?;
                        if !matches!(attr.key.as_ref(), "location" | "schemaLocation") {
                            continue;
                        }
                        let value = attr
                            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .map_err(|e| error(e.to_string()))?;
                        if value.is_empty() {
                            continue;
                        }
                        if value.contains(':') || Path::new(value.as_ref()).is_absolute() {
                            return Err(format!(
                                "{}: use a local relative path for SOAP import {value:?}",
                                path.display()
                            ));
                        }
                        pending.push(path.parent().unwrap_or(Path::new("")).join(value.as_ref()));
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
    }
    seen.remove(wsdl);
    Ok(seen.into_iter().collect())
}

impl codegen::Input for Input {
    const PUBLIC_DIR: Option<&str> = Some(OUTPUT_DIR);

    fn path(&self) -> &Path {
        &self.wsdl
    }

    fn imports(&self) -> impl Iterator<Item = &Path> {
        self.imports.iter().map(PathBuf::as_path)
    }

    fn tools(&self) -> impl Iterator<Item = Tool> {
        match self.backend {
            Backend::Kdsoap { .. } => [Tool::KdWsdl2Cpp, Tool::Moc],
            Backend::Gsoap { .. } => [Tool::Wsdl2h, Tool::SoapCpp2],
        }
        .into_iter()
    }

    fn packages(&self) -> impl Iterator<Item = Package<'_>> {
        let packages: &[Package<'static>] = match self.backend {
            Backend::Kdsoap { server: true, .. } => &[
                ExactOrCMake(KD_SERVER),
                ExactOrCMake(KD_CLIENT),
                ExactOrCMake("Qt6Core"),
            ],
            Backend::Kdsoap { .. } => &[ExactOrCMake(KD_CLIENT), ExactOrCMake("Qt6Core")],
            Backend::Gsoap { c: true, .. } => &[ExactOrCMake(GSOAP_C)],
            Backend::Gsoap { .. } => &[ExactOrCMake("gsoap++")],
        };
        packages.iter().copied()
    }

    fn headers(&self) -> impl Iterator<Item = PathBuf> {
        self.backend.headers().into_iter().map(PathBuf::from)
    }

    fn label(&self) -> String {
        let tools = match self.backend {
            Backend::Kdsoap { .. } => "kdwsdl2cpp",
            Backend::Gsoap { .. } => "wsdl2h / soapcpp2",
        };
        format!("{tools} {}", self.wsdl.display())
    }
}

impl Input {
    pub(crate) fn plan(&self, plan: &mut Plan, out: &Path, host: &dyn Host) {
        let wsdl = host.source(&self.wsdl);
        let with_imports = |step: Step| {
            self.imports
                .iter()
                .fold(step, |step, path| step.depends_on(host.source(path)))
        };
        match &self.backend {
            Backend::Kdsoap { header, server } => {
                let header = out.join(header);
                let cpp = header.with_extension("cpp");
                let base = header.with_extension("");
                let mut step = host
                    .step(Tool::KdWsdl2Cpp, &wsdl, &cpp)
                    .role(Role::Source)
                    .also_writes(&header)
                    .arg("--use-local-files-only");
                if *server {
                    step = step.arg("--server");
                }
                plan.push(with_imports(step.arg("--both").arg(&base).arg_input()));
                let stem = base.file_name().unwrap().to_string_lossy();
                let moc = host.moc(&header, out.join(format!("moc_{stem}.cpp")));
                plan.steps.extend(moc.map(|step| step.role(Role::Source)));
            }
            Backend::Gsoap {
                c,
                proxies,
                maps,
                alias,
            } => {
                let interface = out.join("wsdl-interface.h");
                let gs = host.gsoap_support(&host.tool(Tool::Wsdl2h));
                let mut wsdl_step = host
                    .step(Tool::Wsdl2h, &wsdl, &interface)
                    .stage(Stage::Input);
                if *c {
                    wsdl_step = wsdl_step.arg("-c");
                }
                if let Some(typemap) = &gs.typemap {
                    wsdl_step = wsdl_step.arg("-t").arg(typemap).depends_on(typemap);
                }
                plan.push(with_imports(wsdl_step.arg_output("-o").arg_input()));
                let ext = if *c { "c" } else { "cpp" };
                let source = out.join(format!("soapC.{ext}"));
                let mut step = host
                    .step(Tool::SoapCpp2, &interface, &source)
                    .role(Role::Source)
                    .also_writes(out.join("soapH.h"))
                    .also_writes(out.join("soapStub.h"))
                    .args(["-C", "-L", "-x", "-d"])
                    .arg(out);
                if *c {
                    step = step.arg("-c");
                }
                if let Some(imports) = &gs.imports {
                    step = step.arg("-I").arg(imports);
                }
                if proxies.is_empty() {
                    step = step.also_compiles(out.join(format!("soapClient.{ext}")));
                } else {
                    step = step.arg("-j");
                    for proxy in proxies {
                        let header = out.join(proxy);
                        step = step
                            .also_compiles(header.with_extension("cpp"))
                            .also_writes(header);
                    }
                }
                for map in maps {
                    step = step.also_writes(out.join(map));
                }
                plan.push(step.arg_input());
                if let Some(alias) = alias {
                    plan.write(
                        out.join(alias),
                        "#pragma once\n#include \"soapH.h\"\n".into(),
                        Role::Other,
                    );
                }
            }
        }
    }
}

#[derive(Default)]
pub struct GsoapSupport {
    pub typemap: Option<PathBuf>,
    pub imports: Option<PathBuf>,
}

impl GsoapSupport {
    pub(crate) fn installed(tool: &Path) -> Self {
        let dir = tool
            .parent()
            .and_then(Path::parent)
            .map(|p| p.join("share/gsoap"));
        let find = |name| {
            dir.iter()
                .cloned()
                .chain([
                    PathBuf::from("/usr/local/share/gsoap"),
                    PathBuf::from("/usr/share/gsoap"),
                ])
                .map(|dir| dir.join(name))
                .find(|path| path.exists())
        };
        Self {
            typemap: find("WS/typemap.dat"),
            imports: find("import"),
        }
    }
}

#[test]
fn qt_resource_alias_does_not_satisfy_kdsoap_package_lookup() {
    use crate::system::{Package, Snapshot, SysDep, System};

    let snapshot = Snapshot {
        packages: ["qt6-core", KD_CLIENT]
            .map(|name| Package {
                name: name.into(),
                ..Default::default()
            })
            .into(),
        ..Default::default()
    };
    let system = System::new(snapshot, Default::default(), Default::default());
    let mut inputs = codegen::Inputs::default();
    inputs.qt.qrc.push("app.qrc".into());
    assert_eq!(
        inputs.packages(&system).unwrap(),
        [SysDep::Pkg("qt6-core".into())]
    );
    inputs.soap.push(Input {
        wsdl: "service.wsdl".into(),
        imports: Vec::new(),
        backend: Backend::Kdsoap {
            header: "wsdl_service.h".into(),
            server: false,
        },
    });
    assert_eq!(
        inputs.packages(&system).unwrap_err(),
        "service.wsdl needs the Qt6Core development package"
    );
}
