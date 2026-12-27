//! Protocol Buffer and gRPC bindings generated with protoc.

use crate::codegen::{self, Host, Plan, Role, Tool, arg, has_extension};
use crate::system::{SysDep, System};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const OUTPUT_DIR: &str = "protobuf";

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Backend {
    C,
    Cpp,
}

impl Backend {
    fn header(self) -> &'static str {
        match self {
            Self::C => "pb-c.h",
            Self::Cpp => "pb.h",
        }
    }

    fn source(self) -> &'static str {
        match self {
            Self::C => "pb-c.c",
            Self::Cpp => "pb.cc",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Input {
    pub path: PathBuf,
    root: PathBuf,
    relative: PathBuf,
    backend: Backend,
    grpc: bool,
    packages: &'static [&'static str],
}

pub fn discover(base: &Path, files: &[PathBuf], unresolved: &mut BTreeSet<String>) -> Vec<Input> {
    let schemas: Vec<_> = files
        .iter()
        .filter(|path| path.starts_with(base) && has_extension(path, "proto"))
        .collect();
    if schemas.is_empty() {
        return Vec::new();
    }
    let proto = base.join("proto");
    let root = if schemas.iter().all(|path| path.starts_with(&proto)) {
        &proto
    } else {
        base
    };
    let relative: Vec<_> = schemas
        .iter()
        .filter_map(|path| path.strip_prefix(root).ok().map(|name| (*path, name)))
        .collect();
    let grpc: BTreeSet<_> = relative
        .iter()
        .filter_map(|(_, name)| {
            let header = name.with_extension("grpc.pb.h");
            unresolved.remove(&include_name(&header)).then_some(*name)
        })
        .collect();
    let mut matching = Vec::new();
    for backend in [Backend::C, Backend::Cpp] {
        let mut matched = backend == Backend::Cpp && !grpc.is_empty();
        for (_, name) in &relative {
            matched |= unresolved.remove(&include_name(&name.with_extension(backend.header())));
        }
        if matched {
            matching.push(backend);
        }
    }
    matching
        .into_iter()
        .flat_map(|backend| {
            let grpc = &grpc;
            relative.iter().map(move |(path, name)| {
                let service = backend == Backend::Cpp && grpc.contains(name);
                Input {
                    path: (*path).clone(),
                    root: root.to_path_buf(),
                    relative: name.to_path_buf(),
                    backend,
                    grpc: service,
                    // When present, service schemas supply both runtimes in link order.
                    packages: match backend {
                        Backend::C => &["libprotobuf-c"],
                        Backend::Cpp if service => &["grpc++", "protobuf"],
                        Backend::Cpp if grpc.is_empty() => &["protobuf"],
                        Backend::Cpp => &[],
                    },
                }
            })
        })
        .collect()
}

fn include_name(header: &Path) -> String {
    header.to_string_lossy().replace('\\', "/")
}

/// Protoc writes one prerequisite per continuation line with literal paths.
pub fn depfile_paths(contents: &str) -> Option<impl Iterator<Item = &Path>> {
    let (_, prerequisites) = contents.split_once(": ")?;
    Some(prerequisites.split("\\\n ").map(Path::new))
}

impl codegen::Input for Input {
    const LOOKUP: fn(&System, &str) -> Option<SysDep> = System::exact_package;
    const PUBLIC_DIR: Option<&str> = Some(OUTPUT_DIR);

    fn path(&self) -> &Path {
        &self.path
    }

    fn tools(&self) -> impl Iterator<Item = Tool> {
        let plugin = match self.backend {
            Backend::C => Some(Tool::ProtocGenC),
            Backend::Cpp => self.grpc.then_some(Tool::GrpcCppPlugin),
        };
        std::iter::once(Tool::Protoc).chain(plugin)
    }

    fn packages(&self) -> Vec<&'static str> {
        self.packages.to_vec()
    }

    fn headers(&self) -> Vec<PathBuf> {
        std::iter::once(self.backend.header())
            .chain(self.grpc.then_some("grpc.pb.h"))
            .map(|extension| self.relative.with_extension(extension))
            .collect()
    }
}

impl Input {
    pub(crate) fn plan(&self, plan: &mut Plan, dir: &Path, host: &dyn Host) {
        let source = dir.join(self.relative.with_extension(self.backend.source()));
        let depfile = source.with_added_extension("d");
        let output = match self.backend {
            Backend::C => "--c_out",
            Backend::Cpp => "--cpp_out",
        };
        let mut step = host
            .step(Tool::Protoc, &host.source(&self.path), &source)
            .role(Role::Source)
            .args([
                format!("--proto_path={}", arg(host.source(&self.root))),
                format!("{output}={}", arg(dir)),
                format!("--dependency_out={}", arg(&depfile)),
            ]);
        if self.backend == Backend::C {
            let plugin = host.tool(Tool::ProtocGenC);
            step = step
                .arg(format!("--plugin=protoc-gen-c={}", arg(&plugin)))
                .depends_on(plugin);
        }
        if self.grpc {
            let plugin = host.tool(Tool::GrpcCppPlugin);
            step = step
                .arg(format!("--grpc_out={}", arg(dir)))
                .arg(format!("--plugin=protoc-gen-grpc={}", arg(&plugin)))
                .depends_on(plugin)
                .also_compiles(dir.join(self.relative.with_extension("grpc.pb.cc")));
        }
        for header in codegen::Input::headers(self) {
            step = step.also_writes(dir.join(header));
        }
        plan.push(step.arg_input().writes_depfile(depfile));
    }
}
