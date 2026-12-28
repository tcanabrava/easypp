//! GLib resource and GDBus binding generation.

use crate::codegen::{Context, Host, Input, Package, Plan, Role, Stage, Step, Tool};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const DBUS_OUTPUT_DIR: &str = "gdbus";

#[derive(Clone, Debug)]
pub struct DbusInput {
    pub path: PathBuf,
    stem: String,
}

/// A `.gresource.xml` manifest.
#[derive(Clone, Debug)]
pub struct Manifest {
    pub path: PathBuf,
}

pub fn discover_dbus(
    files: &[PathBuf],
    unresolved: &mut BTreeSet<String>,
) -> Result<Vec<DbusInput>, String> {
    let mut names = BTreeSet::new();
    let mut inputs = Vec::new();
    for path in files {
        let Some(stem) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".gdbus.xml"))
        else {
            continue;
        };
        if stem.is_empty() || !names.insert(stem) {
            return Err(format!(
                "{} has an empty or duplicate GDBus output name",
                path.display()
            ));
        }
        let input = DbusInput {
            path: path.clone(),
            stem: stem.to_owned(),
        };
        unresolved.remove(&input.header());
        inputs.push(input);
    }
    Ok(inputs)
}

impl Input for DbusInput {
    const TOOLS: &[Tool] = &[Tool::GdbusCodegen];
    const PACKAGES: &[Package] = &[Package::Normalized("gio-2.0")];
    const PUBLIC_DIR: Option<&str> = Some(DBUS_OUTPUT_DIR);

    fn path(&self) -> &Path {
        &self.path
    }

    fn headers(&self) -> impl Iterator<Item = PathBuf> {
        std::iter::once(self.header().into())
    }
}

impl DbusInput {
    fn header(&self) -> String {
        format!("{}.gdbus.h", self.stem)
    }

    pub(crate) fn plan(&self, plan: &mut Plan, dir: &Path, host: &dyn Host) {
        // gdbus-codegen also uses this name in the C source's #include.
        // Keep the output directory out of the header name.
        let basename = format!("{}.gdbus", self.stem);
        let output = dir.join(format!("{basename}.c"));
        plan.push(
            host.step(Tool::GdbusCodegen, &host.source(&self.path), &output)
                .role(Role::Source)
                .arg(format!("--generate-c-code={basename}"))
                .arg("--output-directory")
                .arg(dir)
                .arg_input()
                .also_writes(dir.join(self.header())),
        );
    }
}

/// Whether a component's compile flags, `-isystem <dir>` pairs among them,
/// include GLib's headers.
pub fn used(cflags: &[String]) -> bool {
    cflags
        .iter()
        .any(|flag| Path::new(flag).ends_with("glib-2.0"))
}

/// Whether a program links GTK. GtkBuilder finds the signal handlers and
/// widget types of a `.ui` file by name among the program's exported symbols.
pub fn links_gtk(flags: &[String]) -> bool {
    flags
        .iter()
        .any(|flag| matches!(flag.as_str(), "-lgtk-3" | "-lgtk-4"))
}

pub fn symbol(component: &str, index: usize) -> String {
    let component = component.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    format!("easypp_{component}_gresource_{index}")
}

pub fn resource(host: &dyn Host, manifest: &Path, output: &Path, symbol: &str) -> Step {
    let depfile = output.with_extension("d");
    host.step(Tool::GlibCompileResources, manifest, output)
        .stage(Stage::Generate)
        .role(Role::Resource)
        .args(["--generate-source", "--c-name", symbol, "--sourcedir"])
        .arg(manifest.parent().unwrap())
        .arg_output("--target")
        .arg("--dependency-file")
        .arg(&depfile)
        .arg_input()
        .writes_depfile(depfile)
}

pub(crate) fn manifests(files: &[PathBuf]) -> Vec<Manifest> {
    files
        .iter()
        .filter(|path| path.to_string_lossy().ends_with(".gresource.xml"))
        .map(|path| Manifest { path: path.clone() })
        .collect()
}

/// GLib resources, like Qt resources, register themselves at program startup.
impl Input for Manifest {
    const TOOLS: &[Tool] = &[Tool::GlibCompileResources];
    const PACKAGES: &[Package] = &[Package::Normalized("gio-2.0")];
    const ROLE: Role = Role::Resource;

    fn path(&self) -> &Path {
        &self.path
    }

    fn label(&self) -> String {
        format!("GResource {}", self.path.display())
    }
}

pub(crate) fn plan(plan: &mut Plan, manifests: &[Manifest], ctx: &Context) {
    let dir = ctx.gen_dir;
    for (i, manifest) in manifests.iter().enumerate() {
        let output = dir.join(format!("gresource_{i}.c"));
        let symbol = symbol(&dir.to_string_lossy(), i);
        plan.push(resource(ctx, &manifest.path, &output, &symbol));
    }
}
