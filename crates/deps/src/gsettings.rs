//! Install the project's GSettings schemas. GLib reads one cache per data
//! directory, so installed schemas share theirs with other programs. `glib.lua`
//! compiles the project's own cache.

use crate::scripted::Input;
use std::path::Path;
use std::process::Command;

/// The schema directory inside `share/`.
pub const DIRECTORY: &str = "glib-2.0/schemas";
pub const CACHE: &str = "glib-2.0/schemas/gschemas.compiled";

/// Tests keep their settings in memory, so they neither change the user's
/// settings nor each other's. A variable the user set wins.
pub const TEST_ENVIRONMENT: [(&str, &str); 1] = [("GSETTINGS_BACKEND", "memory")];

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

/// The schemas among the project's data files.
pub fn find(data: &[Input]) -> Option<&Input> {
    data.iter()
        .find(|input| input.outputs() == [Path::new(CACHE)])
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
    let output = Command::new("glib-compile-schemas")
        .arg(directory)
        .output()
        .map_err(|e| error(format!("glib-compile-schemas: {e}")))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(error(String::from_utf8_lossy(&output.stderr).into_owned()))
    }
}
