//! GLib resource and GDBus binding generation.

use crate::codegen::{Context, Plan, Role, Stage, Step, Tool};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const TOOL: &str = "glib-compile-resources";
pub const DBUS_OUTPUT_DIR: &str = "gdbus";

#[derive(Clone, Debug)]
pub struct DbusInput {
    pub path: PathBuf,
    stem: String,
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

impl DbusInput {
    pub fn header(&self) -> String {
        format!("{}.gdbus.h", self.stem)
    }

    pub fn plan(&self, plan: &mut Plan, dir: &Path, program: &Path, input: PathBuf) {
        // gdbus-codegen also uses this name in the C source's #include.
        // Keep the output directory out of the header name.
        let basename = format!("{}.gdbus", self.stem);
        plan.push(
            Step::new(
                Tool::GdbusCodegen.name(),
                program,
                &input,
                dir.join(format!("{basename}.c")),
            )
            .role(Role::Source)
            .arg(format!("--generate-c-code={basename}"))
            .arg("--output-directory")
            .arg(dir)
            .arg(input)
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

pub fn resource(program: &Path, manifest: &Path, output: &Path, symbol: &str) -> Step {
    let depfile = output.with_extension("d");
    Step::new(TOOL, program, manifest, output)
        .stage(Stage::Generate)
        .role(Role::Resource)
        .args(["--generate-source", "--c-name", symbol, "--sourcedir"])
        .arg(manifest.parent().unwrap())
        .arg("--target")
        .arg(output)
        .arg("--dependency-file")
        .arg(&depfile)
        .arg(manifest)
        .writes_depfile(depfile)
}

pub fn manifests(files: &[PathBuf]) -> Vec<PathBuf> {
    files
        .iter()
        .filter(|path| path.to_string_lossy().ends_with(".gresource.xml"))
        .cloned()
        .collect()
}

/// GLib resources, like Qt resources, register themselves at program startup.
pub fn plan(plan: &mut Plan, manifests: &[PathBuf], ctx: &Context) {
    let dir = ctx.gen_dir;
    for (i, manifest) in manifests.iter().enumerate() {
        let output = dir.join(format!("gresource_{i}.c"));
        let symbol = symbol(&dir.to_string_lossy(), i);
        plan.push(resource(
            ctx.tools.path(Tool::GlibCompileResources),
            manifest,
            &output,
            &symbol,
        ));
    }
}
