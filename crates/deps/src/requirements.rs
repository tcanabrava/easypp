//! Dependencies whose module names differ from the headers or tools they provide.

use easypp_core::{layout::ExecutableSelection, source};
use std::path::Path;

pub enum Probe {
    Header(String),
    Executable(&'static str),
}

pub struct Requirement {
    pub probe: Probe,
    /// Explicit provider families, or an empty slice to infer them from the header.
    pub families: &'static [&'static str],
}

impl Requirement {
    pub fn label(&self) -> String {
        match &self.probe {
            Probe::Header(header) => format!("<{header}>"),
            Probe::Executable(tool) => tool.to_string(),
        }
    }
}

pub fn for_project(root: &Path, pmix: bool, executables: &ExecutableSelection) -> Vec<Requirement> {
    let mut headers = source::project_includes(root, executables);
    let cuda_headers = headers.remove("cuda_runtime.h") | headers.remove("cuda_runtime_api.h");
    headers.remove("");
    let mut requirements = Vec::new();
    if cuda_headers || source::uses_cuda(root, executables) {
        requirements.push(Requirement {
            probe: Probe::Executable("nvcc"),
            families: &["CUDA"],
        });
    }
    for header in headers {
        // The managed PMIx launcher uses the Open MPI stack. If MPI is
        // already usable in the invoking environment, keep that stack.
        let families: &[_] = match (header.as_str(), pmix) {
            ("mpi.h", true) => &["OpenMPI"],
            ("mpi.h", false) => &["OpenMPI", "MPICH"],
            _ => &[],
        };
        requirements.push(Requirement {
            probe: Probe::Header(header),
            families,
        });
    }
    requirements
}
