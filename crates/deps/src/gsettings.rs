//! Compile the project's GSettings schemas. GLib reads one cache per data
//! directory, so installed schemas share theirs with other programs.

use crate::codegen::{Need, Step, Tool, Tools};
use easypp_core::layout;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The schema directory inside `share/`.
pub const DIRECTORY: &str = "glib-2.0/schemas";
pub const CACHE: &str = "glib-2.0/schemas/gschemas.compiled";

/// Tests keep their settings in memory, so they neither change the user's
/// settings nor each other's. A variable the user set wins.
pub const TEST_ENVIRONMENT: [(&str, &str); 1] = [("GSETTINGS_BACKEND", "memory")];

#[derive(Debug)]
pub struct Schemas {
    directory: PathBuf,
    files: Vec<PathBuf>,
}

/// Files that `glib-compile-schemas` reads from its directory.
pub fn is_schema_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            [".gschema.xml", ".enums.xml", ".gschema.override"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
        })
}

pub fn files_in(directory: &Path) -> Vec<PathBuf> {
    let mut files = layout::sorted_entries(directory);
    files.retain(|path| is_schema_file(path) && path.is_file());
    files
}

impl Schemas {
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    pub fn step(&self, share: &Path, tools: &Tools) -> Step {
        command(
            tools.path(Tool::GlibCompileSchemas),
            &self.directory,
            &share.join(CACHE),
        )
        // The directory itself changes when a schema is added or removed.
        .dependencies(self.files.iter().chain([&self.directory]).cloned())
    }
}

pub fn command(program: &Path, directory: &Path, output: &Path) -> Step {
    Step::new(Tool::GlibCompileSchemas.name(), program, directory, output)
        // Without this, GLib skips a broken file and reports success.
        .arg("--strict")
        .arg("--targetdir")
        .arg(output.parent().unwrap())
        .arg_input()
}

pub fn discover() -> Result<Option<Schemas>, String> {
    let data = Path::new("data");
    let nested = data.join(DIRECTORY);
    let (top, inner) = (files_in(data), files_in(&nested));
    let (directory, files) = match (top.first(), inner.first()) {
        (Some(first), Some(second)) => {
            return Err(format!(
                "{} and {} are in different folders. Keep all GSettings schemas in {} or in {}",
                first.display(),
                second.display(),
                data.display(),
                nested.display()
            ));
        }
        (Some(_), None) => (data.to_path_buf(), top),
        _ => (nested, inner),
    };
    // Enumerations and overrides alone belong to the schemas of another package.
    let defines = |path: &PathBuf| path.to_string_lossy().ends_with(".gschema.xml");
    Ok(files
        .iter()
        .any(defines)
        .then_some(Schemas { directory, files }))
}

pub fn needs(schemas: Option<&Schemas>) -> Option<Need<'static>> {
    schemas.map(|_| Need::new(Tool::GlibCompileSchemas, "GSettings schemas"))
}

/// Rebuild the cache of an installed schema directory. It covers the schemas
/// of every program there, so another program's broken schema is not an error.
/// GLib removes the cache along with the last schema.
pub fn refresh(directory: &Path) -> Result<(), String> {
    let error = |reason: String| {
        format!(
            "cannot update the GSettings cache in {}: {}",
            directory.display(),
            reason.trim()
        )
    };
    let output = Command::new(Tool::GlibCompileSchemas.name())
        .arg(directory)
        .output()
        .map_err(|e| error(format!("glib-compile-schemas: {e}")))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(error(String::from_utf8_lossy(&output.stderr).into_owned()))
    }
}
