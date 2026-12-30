//! AMD HIP toolkit discovery for native builds.
use easypp_core::{options::Options, process};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Toolkit {
    pub hipcc: PathBuf,
    pub include: PathBuf,
    pub lib: PathBuf,
}

impl Toolkit {
    pub fn link_flags(&self) -> [String; 2] {
        [format!("-L{}", self.lib.display()), "-lamdhip64".into()]
    }

    pub fn discover(opts: &Options) -> Result<Self, String> {
        if !cfg!(target_os = "linux") || opts.cross.is_some() {
            return Err("AMD HIP builds require a native Linux target.".into());
        }
        if opts.shared {
            return Err("HIP projects currently require --linkage static.".into());
        }
        if std::env::var_os("HIP_PLATFORM").is_some_and(|platform| platform != "amd") {
            return Err("AMD HIP builds require HIP_PLATFORM=amd.".into());
        }
        let hipcc = process::compiler_in_path("hipcc").ok_or(
            "HIP sources require hipcc from AMD ROCm. Add the ROCm bin directory to PATH.",
        )?;
        let root = ["HIP_PATH", "ROCM_PATH"]
            .into_iter()
            .filter_map(std::env::var_os)
            .find(|path| !path.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                let compiler = hipcc.canonicalize().ok()?;
                compiler.parent()?.parent().map(Path::to_owned)
            })
            .ok_or_else(|| format!("cannot locate ROCm for {}", hipcc.display()))?;
        // The runtime search path must also work outside the project directory.
        let root = std::path::absolute(&root)
            .map_err(|e| format!("cannot resolve ROCm directory {}: {e}", root.display()))?;
        let missing = |file: &str| {
            format!(
                "missing {file} under {}. Install the HIP development files matching {} or set ROCM_PATH.",
                root.display(),
                hipcc.display()
            )
        };
        let include = root.join("include");
        if !include.join("hip/hip_runtime.h").is_file() {
            return Err(missing("hip/hip_runtime.h"));
        }
        let lib = [
            root.join("lib"),
            root.join("lib64"),
            root.join(format!("lib/{}-linux-gnu", std::env::consts::ARCH)),
        ]
        .into_iter()
        .find(|dir| dir.join("libamdhip64.so").is_file())
        .ok_or_else(|| missing("libamdhip64.so"))?;
        Ok(Self {
            hipcc,
            include,
            lib,
        })
    }
}
