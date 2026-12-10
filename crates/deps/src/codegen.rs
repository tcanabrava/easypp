use std::path::PathBuf;

/// One code-generation command.
pub struct Step {
    pub tool: &'static str,
    pub input: PathBuf,
    pub output: PathBuf,
    pub cmd: Vec<String>,
    /// Files whose change makes the output stale.
    pub inputs: Vec<PathBuf>,
    pub additional_outputs: Vec<PathBuf>,
}
