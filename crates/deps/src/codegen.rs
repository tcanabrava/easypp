//! The shared shape of every code generator: commands to run, the order to run
//! them in, and what each generated file is for.
//!
//! A generator only decides which inputs it owns and which commands turn them
//! into files. The build engine runs, tracks and prunes every step the same
//! way, using the [`Stage`] and [`Role`] recorded here.

mod generator;
mod inputs;
mod tools;

pub use generator::{Generator, Host, Input, Package};
pub use inputs::{Context, Inputs};
pub(crate) use tools::find_tool;
pub use tools::{Need, Tool, Tools};

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// When a step runs. Every step of a stage may run in parallel, after all
/// steps of the stages before it.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Stage {
    /// Intermediate inputs for source generators.
    Input,
    /// Headers and translation units that later generators read or include,
    /// and generators nothing else depends on.
    Prepare,
    /// moc, rcc and catalogs, which can need the headers of [`Stage::Prepare`].
    Generate,
    /// moc for source files, which can include the moc output of their headers.
    MocSource,
    /// Collect moc metadata that other components' generators consume.
    Collect,
    /// QML type registration, which reads moc's metatype JSON.
    Register,
    /// Resource bundles that embed the outputs of earlier stages.
    Bundle,
}

impl Stage {
    pub const ALL: [Self; 7] = [
        Self::Input,
        Self::Prepare,
        Self::Generate,
        Self::MocSource,
        Self::Collect,
        Self::Register,
        Self::Bundle,
    ];
}

/// What the primary output of a step is used for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    /// Compiled into the component itself.
    Source,
    /// Compiled and linked straight into every program that uses the
    /// component. Self-registering objects would be dropped from an archive.
    Resource,
    /// Included, embedded, installed or read by another generator.
    Other,
}

/// How a generator writes the list of files it read.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DepfileFormat {
    #[default]
    Make,
    /// A Make rule for resources, whose files can be behind symlinks.
    Glib,
    Protoc,
    Qsb,
}

impl DepfileFormat {
    /// protoc and qsb write literal paths with different continuation
    /// separators. Only remove line endings, since spaces can be part of a path.
    pub fn paths(self, contents: &str) -> Option<Vec<PathBuf>> {
        let (start, separator) = match self {
            Self::Protoc => (": ", "\\\n "),
            Self::Qsb => (": \\\n  ", " \\\n  "),
            Self::Make | Self::Glib => return Some(easypp_core::depfile::paths(contents)),
        };
        let text = contents.replace("\r\n", "\n");
        let (_, paths) = text.trim_end_matches('\n').split_once(start)?;
        paths
            .split(separator)
            .map(|p| (!p.is_empty() && !p.contains('\n')).then(|| PathBuf::from(p)))
            .collect()
    }
}

/// One code-generation command.
#[derive(Clone, Debug)]
pub struct Step {
    /// An external generator, absent for compiler commands.
    pub tool: Option<Tool>,
    /// Label shown while generating, such as `moc` or `rcc (QML)`.
    pub label: Cow<'static, str>,
    pub stage: Stage,
    pub role: Role,
    /// The input named in progress output.
    pub input: PathBuf,
    pub output: PathBuf,
    pub cmd: Vec<OsString>,
    /// Publish standard output instead of having the command write the file.
    pub stdout: bool,
    /// Track extra files emitted beside the primary output in a private directory.
    pub track_auxiliary: bool,
    /// Files whose change makes the output stale.
    pub inputs: Vec<PathBuf>,
    pub additional_outputs: Vec<PathBuf>,
    /// Additional outputs compiled into the component.
    pub additional_sources: Vec<PathBuf>,
    /// Make-style list of inputs discovered by the generator itself.
    pub depfile: Option<PathBuf>,
    pub depfile_format: DepfileFormat,
}

pub(crate) fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension().is_some_and(|ext| ext == extension)
}

/// Files that generated headers select by name, such as `echo.xml` for `echo_proxy.h`.
pub(crate) fn by_stem<'a>(
    files: impl IntoIterator<Item = &'a PathBuf>,
    extension: &str,
) -> BTreeMap<&'a str, Vec<&'a PathBuf>> {
    let mut stems = BTreeMap::<_, Vec<_>>::new();
    for file in files.into_iter().filter(|f| has_extension(f, extension)) {
        if let Some(stem) = file.file_stem().and_then(|stem| stem.to_str()) {
            stems.entry(stem).or_default().push(file);
        }
    }
    stems
}

/// Command-line text for a path or argument.
pub fn arg(value: impl AsRef<OsStr>) -> String {
    value.as_ref().to_string_lossy().into_owned()
}

impl Step {
    /// Run `program` on `input` to write `output`. The input is also the first
    /// dependency; the step defaults to [`Stage::Prepare`] and [`Role::Other`].
    pub fn new(
        tool: Tool,
        program: impl AsRef<OsStr>,
        input: impl Into<PathBuf>,
        output: impl Into<PathBuf>,
    ) -> Self {
        let mut step = Self::command(tool.name(), program, input, output);
        step.tool = Some(tool);
        step
    }

    pub fn command(
        label: impl Into<Cow<'static, str>>,
        program: impl AsRef<OsStr>,
        input: impl Into<PathBuf>,
        output: impl Into<PathBuf>,
    ) -> Self {
        let input = input.into();
        Self {
            tool: None,
            label: label.into(),
            stage: Stage::Prepare,
            role: Role::Other,
            inputs: vec![input.clone()],
            input,
            output: output.into(),
            cmd: vec![program.as_ref().to_owned()],
            stdout: false,
            track_auxiliary: false,
            additional_outputs: Vec::new(),
            additional_sources: Vec::new(),
            depfile: None,
            depfile_format: DepfileFormat::Make,
        }
    }

    pub fn outputs(&self) -> impl Iterator<Item = &PathBuf> {
        std::iter::once(&self.output).chain(&self.additional_outputs)
    }

    /// The outputs compiled into the component.
    pub fn sources(&self) -> impl Iterator<Item = &PathBuf> {
        let output = (self.role == Role::Source).then_some(&self.output);
        output.into_iter().chain(&self.additional_sources)
    }

    /// Show another name than the tool's while generating.
    pub fn label(mut self, label: &'static str) -> Self {
        self.label = label.into();
        self
    }

    pub fn stage(mut self, stage: Stage) -> Self {
        self.stage = stage;
        self
    }

    pub fn role(mut self, role: Role) -> Self {
        self.role = role;
        self
    }

    pub fn arg(mut self, value: impl AsRef<OsStr>) -> Self {
        self.cmd.push(value.as_ref().to_owned());
        self
    }

    pub fn args<I>(mut self, values: I) -> Self
    where
        I: IntoIterator,
        I::Item: AsRef<OsStr>,
    {
        self.cmd
            .extend(values.into_iter().map(|value| value.as_ref().to_owned()));
        self
    }

    /// Pass the input as the next argument.
    pub fn arg_input(mut self) -> Self {
        self.cmd.push(self.input.clone().into());
        self
    }

    /// Pass the output after `option`.
    pub fn arg_output(mut self, option: &str) -> Self {
        self.cmd.extend([option.into(), self.output.clone().into()]);
        self
    }

    /// Also regenerate when `path` changes.
    pub fn depends_on(mut self, path: impl Into<PathBuf>) -> Self {
        self.inputs.push(path.into());
        self
    }

    /// Replace the dependencies, for steps whose labelled input is not what
    /// they read.
    pub fn dependencies(mut self, paths: impl IntoIterator<Item = PathBuf>) -> Self {
        self.inputs = paths.into_iter().collect();
        self
    }

    /// Another file the command writes beside its primary output.
    pub fn also_writes(mut self, path: impl Into<PathBuf>) -> Self {
        self.additional_outputs.push(path.into());
        self
    }

    pub fn also_compiles(mut self, path: PathBuf) -> Self {
        self.additional_outputs.push(path.clone());
        self.additional_sources.push(path);
        self
    }

    pub fn writes_depfile(mut self, path: PathBuf, format: DepfileFormat) -> Self {
        self.depfile_format = format;
        self.additional_outputs.push(path.clone());
        self.depfile = Some(path);
        self
    }

    pub fn capture_stdout(mut self) -> Self {
        self.stdout = true;
        self
    }

    pub fn track_auxiliary(mut self, track: bool) -> Self {
        self.track_auxiliary = track;
        self
    }
}

/// A file easypp writes itself, such as a resource manifest.
#[derive(Clone, Debug)]
pub struct GeneratedFile {
    pub path: PathBuf,
    pub contents: String,
    pub role: Role,
}

/// Everything generated for one component.
#[derive(Default, Debug)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub files: Vec<GeneratedFile>,
}

impl Plan {
    pub fn push(&mut self, step: Step) -> &Step {
        self.steps.push(step);
        self.steps.last().unwrap()
    }

    pub fn write(&mut self, path: PathBuf, contents: String, role: Role) {
        self.files.push(GeneratedFile {
            path,
            contents,
            role,
        });
    }

    pub fn uses(&self, tool: Tool) -> bool {
        self.steps.iter().any(|step| step.tool == Some(tool))
    }

    pub fn stage(&self, stage: Stage) -> impl Iterator<Item = &Step> {
        self.steps.iter().filter(move |step| step.stage == stage)
    }

    fn outputs(&self, role: Role) -> impl Iterator<Item = &Path> + Clone {
        self.steps
            .iter()
            .filter(move |step| step.role == role)
            .map(|step| step.output.as_path())
            .chain(
                self.files
                    .iter()
                    .filter(move |file| file.role == role)
                    .map(|file| file.path.as_path()),
            )
    }

    /// Generated sources compiled into the component itself.
    pub fn sources(&self) -> impl Iterator<Item = &Path> + Clone {
        self.outputs(Role::Source).chain(
            self.steps
                .iter()
                .flat_map(|step| step.additional_sources.iter().map(PathBuf::as_path)),
        )
    }

    /// Generated resource and registration sources, linked directly into programs.
    pub fn resources(&self) -> impl Iterator<Item = &Path> + Clone {
        self.outputs(Role::Resource)
    }

    /// Every file a step writes, including those it only records in an
    /// auxiliary manifest, which the caller lists separately.
    pub fn written_files(&self) -> impl Iterator<Item = &Path> {
        self.steps
            .iter()
            .flat_map(Step::outputs)
            .chain(self.files.iter().map(|file| &file.path))
            .map(PathBuf::as_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generator_dependencies_preserve_literal_paths_and_handle_line_endings() {
        for (format, text) in [
            (DepfileFormat::Protoc, "out: a #b\\\n dir/c \n"),
            (DepfileFormat::Qsb, "out: \\\n  a #b \\\n  dir/c \n"),
        ] {
            for rule in [
                text.to_owned(),
                text.replace('\n', "\r\n"),
                text.trim_end_matches('\n').to_owned(),
            ] {
                assert_eq!(
                    format.paths(&rule).unwrap(),
                    [Path::new("a #b"), Path::new("dir/c ")]
                );
            }
            assert!(format.paths("out: \n").is_none());
        }
        assert_eq!(
            DepfileFormat::Make.paths("out: a\\ b.h\n").unwrap(),
            [Path::new("a b.h")]
        );
    }

    #[test]
    fn builds_commands_and_classifies_outputs() {
        let mut plan = Plan::default();
        plan.push(
            Step::new(Tool::Uic, "/qt/uic", "a/form.ui", "gen/ui_form.h")
                .arg("a/form.ui")
                .args(["-o", "gen/ui_form.h"]),
        );
        plan.push(
            Step::new(Tool::Moc, "/qt/moc", Path::new("a/w.hpp"), "gen/moc_w.cpp")
                .label("header metadata")
                .stage(Stage::Generate)
                .role(Role::Source)
                .depends_on("gen/predefs.h"),
        );
        plan.write("gen/loader.cpp".into(), String::new(), Role::Resource);
        assert_eq!(
            plan.steps[0].cmd,
            ["/qt/uic", "a/form.ui", "-o", "gen/ui_form.h"]
        );
        assert_eq!(
            plan.steps[1].inputs,
            [Path::new("a/w.hpp"), Path::new("gen/predefs.h")]
        );
        assert_eq!(
            plan.sources().collect::<Vec<_>>(),
            [Path::new("gen/moc_w.cpp")]
        );
        assert_eq!(
            plan.resources().collect::<Vec<_>>(),
            [Path::new("gen/loader.cpp")]
        );
        assert_eq!(plan.stage(Stage::Generate).count(), 1);
        assert_eq!(plan.steps[1].label, "header metadata");
        assert!(plan.uses(Tool::Moc) && !plan.uses(Tool::Rcc));
    }
}
