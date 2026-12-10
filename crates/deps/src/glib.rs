//! GLib resource discovery and generation.

use crate::codegen::Step;
use crate::system::{SysDep, System};
use easypp_core::{depfile, process};
use std::fs;
use std::path::{Path, PathBuf};

pub fn manifests(files: &[PathBuf]) -> Vec<PathBuf> {
    files
        .iter()
        .filter(|path| path.to_string_lossy().ends_with(".gresource.xml"))
        .cloned()
        .collect()
}

pub fn dependency(manifests: &[PathBuf], system: &System) -> Result<Option<SysDep>, String> {
    if manifests.is_empty() {
        return Ok(None);
    }
    if !process::in_path("glib-compile-resources") {
        return Err(
            "GResource manifests need glib-compile-resources (install GLib development tools)"
                .into(),
        );
    }
    system
        .package("gio-2.0")
        .map(Some)
        .ok_or_else(|| "GResource manifests need GIO development headers".into())
}

/// GLib resources, like Qt resources, register themselves at program startup.
pub fn plan(manifests: &[PathBuf], dir: &Path) -> Vec<Step> {
    let mut steps = Vec::new();
    for (i, manifest) in manifests.iter().enumerate() {
        let output = dir.join(format!("gresource_{i}.c"));
        let depfile = output.with_extension("d");
        let mut inputs = vec![manifest.clone()];
        if let Ok(text) = fs::read_to_string(&depfile) {
            inputs.extend(depfile::paths(&text));
        }
        steps.push(Step {
            tool: "glib-compile-resources",
            input: manifest.clone(),
            output: output.clone(),
            cmd: vec![
                "glib-compile-resources".into(),
                "--generate-source".into(),
                "--c-name".into(),
                format!(
                    "easypp_{}_gresource_{i}",
                    dir.to_string_lossy()
                        .replace(|c: char| !c.is_ascii_alphanumeric(), "_")
                ),
                "--sourcedir".into(),
                manifest.parent().unwrap().display().to_string(),
                "--target".into(),
                output.display().to_string(),
                "--dependency-file".into(),
                depfile.display().to_string(),
                manifest.display().to_string(),
            ],
            inputs,
            additional_outputs: vec![depfile],
        });
    }
    steps
}
