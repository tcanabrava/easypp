//! Build inputs, code generation, and the editor compilation database.

use super::compile::{
    CompileClass, CompileMode, CompileUnit, base_includes, compile_class_flags, compile_command,
    compile_units, source_flags,
};
use super::jobs::{Job, JobRunner, auxiliary_outputs};
use super::{object_path, path_str};
use crate::project::{BuildInputs, Kind, Project, Target};
use easypp_core::{
    generated,
    layout::{BUILD_DIR, ExecutableSelection},
    options::Options,
    parallel::TaskGraph,
    source::Lang,
    toolchain,
};
use easypp_deps::{
    codegen::{self, DepfileFormat, Step as CodegenStep, Tool},
    scripted::QmlModule,
};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Written at the project root, where every LSP looks for it.
pub const COMPILE_DB: &str = "compile_commands.json";

#[derive(Hash, serde::Serialize)]
struct CompileEntry<'a> {
    directory: &'a str,
    file: String,
    output: String,
    arguments: Vec<String>,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct DatabaseStamp {
    entries: u64,
    modified: SystemTime,
    size: u64,
    preserved: Vec<PathBuf>,
}

impl DatabaseStamp {
    fn current(&self, entries: u64, root: &Path) -> bool {
        self.entries == entries
            && fs::symlink_metadata(COMPILE_DB).is_ok_and(|info| {
                info.is_file()
                    && info.len() == self.size
                    && info.modified().ok() == Some(self.modified)
            })
            && self.preserved.iter().all(|file| root.join(file).is_file())
    }

    fn record(path: &Path, entries: u64, preserved: Vec<PathBuf>) {
        if let Ok(info) = fs::symlink_metadata(COMPILE_DB)
            && info.is_file()
            && let Ok(modified) = info.modified()
            && let Ok(content) = generated::encode_cache(
                path,
                &Self {
                    entries,
                    modified,
                    size: info.len(),
                    preserved,
                },
            )
        {
            let _ = generated::write_if_changed(path, &content);
        }
    }
}

/// A library or program with everything needed to build it, including the
/// files Qt's code generators produce for it.
pub(super) struct Component<'a> {
    /// Project sources, including custom generator outputs, before framework codegen.
    originals: &'a [PathBuf],
    /// Compiler flags for the component, including generated include paths.
    cflags: Vec<String>,
    /// Original rule selectors for generated translation units.
    inputs: HashMap<PathBuf, PathBuf>,
    /// What a script asks for when compiling its output.
    script_flags: HashMap<PathBuf, &'a [String]>,
    pub(super) plan: codegen::Plan,
}

impl Component<'_> {
    pub(super) fn sources(&self) -> impl Iterator<Item = &Path> + Clone {
        self.originals
            .iter()
            .map(PathBuf::as_path)
            .chain(self.plan.sources())
    }

    /// Resource objects are compiled with the component but never put in static archives.
    pub(super) fn all_sources(&self) -> impl Iterator<Item = &Path> + Clone {
        self.sources().chain(self.plan.resources())
    }

    pub(super) fn unit<'a>(&'a self, source: &'a Path) -> CompileUnit<'a> {
        CompileUnit {
            source,
            input: self.inputs.get(source).map_or(source, PathBuf::as_path),
            flags: &self.cflags,
            script_flags: self.script_flags.get(source).copied().unwrap_or_default(),
        }
    }

    pub(super) fn produces_library(&self, opts: &Options) -> bool {
        self.sources().next().is_some() || (opts.shared && self.plan.resources().next().is_some())
    }
}

pub(crate) fn gen_dir(opts: &Options, key: &str) -> PathBuf {
    opts.dir().join("gen").join(key)
}

pub(super) fn moc_predefines_path(opts: &Options) -> PathBuf {
    gen_dir(opts, "easypp").join("moc_predefs.h")
}

pub(crate) fn lib_key(name: &str) -> String {
    format!("libs/{name}")
}

pub(crate) fn target_key(target: &Target) -> String {
    let name = &target.name;
    let sub = match target.kind {
        Kind::Bin => "bin",
        Kind::Test => "tests",
    };
    format!("{sub}/{name}")
}

pub fn qml_typeinfo_path(opts: &Options, target: &Target, module: &QmlModule) -> PathBuf {
    gen_dir(opts, &target_key(target)).join(&module.typeinfo)
}

fn component<'a>(
    project: &Project,
    opts: &Options,
    key: &str,
    collect_qml_metatypes: bool,
    build: &'a BuildInputs,
) -> Component<'a> {
    let gen_dir = gen_dir(opts, key);
    let inputs = &build.codegen;
    let mut cflags = build.cflags.clone();
    cflags.extend(inputs.include_flags(&gen_dir));
    // Headers of used libraries may include their generated headers.
    let qml = inputs.qml_module().is_some();
    let mut library_metatypes = Vec::new();
    for name in &build.compile_libs {
        let lib = &project.libs[name];
        let dir = self::gen_dir(opts, &lib_key(name));
        let codegen = &lib.build.codegen;
        cflags.extend(project.generated.include_flag(&lib.dir));
        cflags.extend(codegen.public_include_flags(&dir));
        if qml && let Some(metatypes) = codegen.metatypes() {
            library_metatypes.push(dir.join(metatypes));
        }
    }
    let mut flags = base_includes();
    flags.extend(cflags.iter().cloned());
    // Generators get these flags, but have none of the compiler's own folders.
    let dirs = project.compiler_include_dirs.iter();
    flags.extend(dirs.map(|dir| format!("-I{}", dir.display())));
    let options = |source: &Path| {
        let options: Vec<_> = project.compile_options(source).cloned().collect();
        toolchain::expanded_compile_flags(&options).into_owned()
    };
    let mut plan = inputs.plan(&codegen::Context {
        release: opts.release,
        tools: &project.tools,
        gen_dir: &gen_dir,
        build: codegen::Build {
            flags: &flags,
            link_flags: &inputs.link_flags,
            predefines: &moc_predefines_path(opts),
            metatypes: qml || collect_qml_metatypes,
            collect: collect_qml_metatypes,
            library_metatypes: &library_metatypes,
            options: &options,
            table: Default::default(),
        },
    });
    if let Some(runner) = &build.unity {
        plan.write(
            gen_dir.join(runner.file_name()),
            runner.source(),
            codegen::Role::Source,
        );
    }
    // The output of moc includes the header it was made from, and grammars
    // contain code of their own.
    let moc = plan
        .steps
        .iter()
        .filter(|step| step.tool == Some(Tool::Moc));
    let mut inputs: HashMap<_, _> = moc
        .map(|step| (step.output.clone(), step.input.clone()))
        .collect();
    let mut script_flags = HashMap::new();
    for input in &build.codegen.scripted {
        for source in input.sources(&gen_dir) {
            script_flags.insert(source.clone(), input.flags());
            if input.language().is_some() {
                inputs.insert(source, input.path().to_owned());
            }
        }
    }
    Component {
        originals: &build.sources,
        cflags,
        inputs,
        script_flags,
        plan,
    }
}

pub struct BuildPlan<'a> {
    pub(super) project: &'a Project,
    pub(super) opts: &'a Options,
    pub(super) libs: BTreeMap<&'a str, Component<'a>>,
    programs: HashMap<(Kind, &'a str), Component<'a>>,
}

impl<'a> BuildPlan<'a> {
    pub fn project(&self) -> &'a Project {
        self.project
    }

    pub fn options(&self) -> &'a Options {
        self.opts
    }

    pub fn new(project: &'a Project, opts: &'a Options) -> Self {
        let qml_dependencies = project.qml_dependencies();
        let libs = project
            .libs
            .iter()
            .map(|(name, lib)| {
                let key = lib_key(name);
                let collect = qml_dependencies.contains(name.as_str());
                let plan = component(project, opts, &key, collect, &lib.build);
                debug_assert_eq!(
                    lib.has_objects(opts.shared),
                    plan.produces_library(opts),
                    "{name}"
                );
                (name.as_str(), plan)
            })
            .collect();
        let programs = project
            .targets()
            .map(|target| {
                let key = (target.kind, target.name.as_str());
                let plan = component(project, opts, &target_key(target), false, &target.build);
                (key, plan)
            })
            .collect();
        Self {
            project,
            opts,
            libs,
            programs,
        }
    }

    /// Sources that contribute objects to the static archive, including generated bindings.
    pub fn archive_sources(&self, name: &str) -> impl Iterator<Item = &Path> {
        self.libs[name].sources()
    }

    pub(super) fn program<'s>(&'s self, target: &'s Target) -> &'s Component<'a> {
        &self.programs[&(target.kind, target.name.as_str())]
    }

    pub(super) fn components(&self) -> impl Iterator<Item = &Component<'a>> {
        self.libs
            .values()
            .chain(self.project.targets().map(|target| self.program(target)))
    }

    /// Generator inputs that the editor's recursive src scan can miss.
    /// Keep the original paths so the watcher sees symlink changes and
    /// missing files. A manifest can reach outside src through `..`.
    pub fn external_generator_inputs(&self) -> impl Iterator<Item = &Path> {
        self.components()
            .flat_map(|component| &component.plan.steps)
            .flat_map(|step| &step.inputs)
            .map(PathBuf::as_path)
            .filter(|path| {
                let relative = path.strip_prefix(&self.project.root).unwrap_or(path);
                !relative.starts_with(BUILD_DIR)
                    && (!relative.starts_with("src")
                        || relative
                            .components()
                            .any(|c| c == std::path::Component::ParentDir))
            })
    }

    /// Generate framework sources and compile module providers for editor tools.
    pub fn generate(&self) -> Result<(), String> {
        let (project, opts) = (self.project, self.opts);
        let plans: Vec<_> = self.components().collect();
        run_codegen(project, &plans, opts)?;

        let units = plans
            .iter()
            .flat_map(|c| c.sources().map(move |src| c.unit(src)));
        compile_units(
            project,
            opts,
            CompileMode::Editor,
            units.chain(
                project
                    .modules
                    .standard_sources()
                    .map(|(src, flags)| CompileUnit::plain(src, flags)),
            ),
        )
        .map(drop)
    }

    fn editor_entries<'b>(&self, directory: &'b str) -> Vec<CompileEntry<'b>> {
        self.components()
            .flat_map(|component| {
                component.originals.iter().map(|src| {
                    let obj = object_path(self.opts, src);
                    let (arguments, _) = compile_command(
                        self.project,
                        self.opts,
                        component.unit(src),
                        &obj,
                        CompileMode::Editor,
                    );
                    CompileEntry {
                        directory,
                        file: path_str(src),
                        output: path_str(&obj),
                        arguments,
                    }
                })
            })
            .collect()
    }

    fn hash_editor_templates(&self, directory: &str, key: &mut DefaultHasher) {
        directory.hash(key);
        let output = self.opts.dir();
        output.hash(key);
        let generated = output.join("gen");
        for component in self.components() {
            let mut classes = HashMap::new();
            for src in component.originals {
                let class = CompileClass::of(self.opts, src, &generated);
                let arguments = classes.entry(class).or_insert_with(|| {
                    let mut flags = DefaultHasher::new();
                    compile_class_flags(self.project, self.opts, class, &component.cflags, false)
                        .hash(&mut flags);
                    flags.finish()
                });
                src.hash(key);
                arguments.hash(key);
                for flag in self.project.compile_options(src) {
                    flag.hash(key);
                }
            }
        }
    }

    /// Rewrites the editor's compilation database when its contents change.
    /// Returns the number of entries when the file was written.
    pub fn write_compile_commands(&self) -> Result<Option<usize>, String> {
        let (project, opts) = (self.project, self.opts);
        let directory = path_str(&project.root);
        let active = (!project.modules.is_empty()).then(|| self.editor_entries(&directory));
        let stamp = opts.cache_dir().join("compile-db-v2.json");
        let mut key = DefaultHasher::new();
        if let Some(active) = &active {
            active.hash(&mut key);
        } else {
            self.hash_editor_templates(&directory, &mut key);
        }
        project.executables.hash(&mut key);
        let key = key.finish();
        // Older versions wrote it under build/, where a stale copy can confuse editors.
        let _ = generated::remove_file(&Path::new(BUILD_DIR).join(COMPILE_DB));
        if opts.cache
            && let Some(previous) = generated::read_cache::<DatabaseStamp>(&stamp)
            && previous.current(key, &project.root)
        {
            return Ok(None);
        }

        let entries = active.unwrap_or_else(|| self.editor_entries(&directory));
        let (changed, preserved) = write_database(&project.root, opts, entries, |file, output| {
            output.starts_with("firmware")
                || (project.executables != ExecutableSelection::ALL
                    && !project
                        .executables
                        .includes(&project.root, super::generator_hook::component_source(file)))
        })?;
        if opts.cache {
            DatabaseStamp::record(&stamp, key, preserved);
        }
        Ok(changed)
    }
}

/// Record the same arguments used for the build, including cached objects.
#[derive(Default)]
pub struct FirmwareCommands(Vec<(PathBuf, PathBuf, Vec<String>)>);

impl FirmwareCommands {
    pub fn record(&mut self, source: &Path, object: &Path, cmd: &[String]) {
        self.0.push((source.into(), object.into(), cmd.to_vec()));
    }

    pub fn write(self, root: &Path, opts: &Options, board: &str) -> Result<(), String> {
        let directory = path_str(root);
        let entries = self
            .0
            .into_iter()
            .map(|(source, output, arguments)| CompileEntry {
                directory: &directory,
                file: path_str(&source),
                output: path_str(&output),
                arguments,
            })
            .collect();
        let board_dir = Path::new("firmware").join(board);
        write_database(root, opts, entries, |_, output| {
            !output.starts_with(&board_dir)
        })?;
        Ok(())
    }
}

fn write_database(
    root: &Path,
    opts: &Options,
    active: Vec<CompileEntry<'_>>,
    preserve: impl Fn(&Path, &Path) -> bool,
) -> Result<(Option<usize>, Vec<PathBuf>), String> {
    let path = Path::new(COMPILE_DB);
    let previous = fs::read_to_string(path).ok();
    let mut entries = active
        .into_iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("cannot serialize {COMPILE_DB}: {e}"))?;
    let mut preserved = Vec::new();
    if let Some(previous) = &previous
        && let Ok(previous) = serde_json::from_str::<Vec<serde_json::Value>>(previous)
    {
        let base = opts.environment_dir();
        for entry in previous {
            if entry["directory"] == root.to_string_lossy().as_ref()
                && let Some(file) = entry["file"].as_str().map(Path::new)
                && let Some(output) = entry["output"].as_str().map(Path::new)
                // Named environments are nested inside the local build directory.
                && let Ok(output) = output.strip_prefix(&base)
                && !output.starts_with("environment")
                && preserve(file, output)
                && root.join(file).is_file()
            {
                preserved.push(file.to_path_buf());
                entries.push(entry);
            }
        }
    }
    let mut content = serde_json::to_string_pretty(&entries)
        .map_err(|e| format!("cannot serialize {COMPILE_DB}: {e}"))?;
    content.push('\n');

    let changed = previous.as_deref() != Some(content.as_str());
    if changed {
        generated::publish(path, &content, true)
            .map_err(|e| format!("cannot write {COMPILE_DB}: {e}"))?;
    }
    Ok((changed.then_some(entries.len()), preserved))
}

/// The step that records the compiler's predefined macros for moc.
pub(super) fn moc_predefines(opts: &Options) -> CodegenStep {
    let output = moc_predefines_path(opts);
    let mut cmd = source_flags(opts, CompileClass::plain(Lang::Cpp), &[], &["-fPIC".into()]);
    // The build runner supplies an empty stdin. Ask the same compiler as
    // the library so moc sees its platform and C++ feature macros.
    cmd.extend(["-dM", "-E", "-x", "c++", "-", "-o"].map(String::from));
    cmd.push(path_str(&output));
    let compiler = cmd.remove(0);
    CodegenStep::command("moc predefines", &compiler, &compiler, output)
        .dependencies([])
        .args(cmd)
}

pub(super) fn run_codegen(
    project: &Project,
    plans: &[&Component],
    opts: &Options,
) -> Result<usize, String> {
    let share = super::generated_share(opts);
    let mut shared = codegen::Plan::default();
    for input in &project.data {
        shared.push(input.step(&share, &project.tools, ""));
    }
    if plans.iter().any(|component| component.plan.uses(Tool::Moc)) {
        shared.push(moc_predefines(opts));
    }
    let plans: Vec<_> = std::iter::once(&shared)
        .chain(plans.iter().map(|component| &component.plan))
        .collect();
    Ok(project.generated.jobs_run + run_plans(&plans, opts)?)
}

/// Write the files and run the stale steps of built-in and project generators.
pub(super) fn run_plans(plans: &[&codegen::Plan], opts: &Options) -> Result<usize, String> {
    let steps = plans.iter().flat_map(|plan| &plan.steps);
    let files = plans.iter().flat_map(|plan| &plan.files);
    // A component may use several generators in parallel. Check every
    // declared output, including side files, before publishing any of them.
    let mut writers = HashMap::new();
    let outputs = steps
        .clone()
        .flat_map(|step| step.outputs().map(move |path| (path, &step.input)))
        .chain(files.clone().map(|file| (&file.path, &file.path)));
    for (path, input) in outputs {
        if let Some(previous) = writers.insert(path, input) {
            return Err(format!(
                "multiple generators write {} from {} and {}",
                path.display(),
                previous.display(),
                input.display()
            ));
        }
    }
    // Find cycles before writing anything.
    let steps: Vec<_> = steps.collect();
    let levels = levels(&steps)?;
    let stages = (0..=levels.iter().copied().max().unwrap_or(0))
        .map(|stage| {
            let steps = steps.iter().zip(&levels);
            order_stage(steps.filter_map(move |(step, level)| (*level == stage).then_some(*step)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    for file in files {
        generated::write_if_changed(&file.path, &file.contents)
            .map_err(|e| format!("cannot write generated input {}: {e}", file.path.display()))?;
    }
    let mut executed = 0;
    for stage in stages {
        executed += run_stage(&stage, opts)?;
    }
    Ok(executed)
}

/// For each step, the earlier ones whose outputs it reads.
fn read_steps<'a>(
    steps: impl Iterator<Item = &'a CodegenStep> + Clone,
) -> impl Iterator<Item = BTreeSet<usize>> {
    let producers: HashMap<_, _> = steps
        .clone()
        .enumerate()
        .flat_map(|(index, step)| step.outputs().map(move |path| (path, index)))
        .collect();
    steps.enumerate().map(move |(index, step)| {
        step.inputs
            .iter()
            .filter_map(|path| producers.get(path).copied())
            .filter(|&producer| producer != index)
            .collect()
    })
}

/// The stage of each step. It is later than those of the steps that it waits for
/// by name, and not earlier than those of the steps whose outputs it reads.
fn levels(steps: &[&CodegenStep]) -> Result<Vec<usize>, String> {
    let names: BTreeSet<_> = steps.iter().flat_map(|step| &step.waits_for).collect();
    let mut levels = vec![0; steps.len()];
    if names.is_empty() {
        return Ok(levels);
    }
    let read: Vec<_> = read_steps(steps.iter().copied()).collect();
    // The steps with each name, except those that come after a step that waits
    // for it: a command can wait for others of its own kind.
    let called = names.iter().map(|name| {
        let mut waiting: Vec<_> = (steps.iter())
            .map(|step| step.waits_for.contains(name))
            .collect();
        while let Some(index) =
            (0..steps.len()).find(|&i| !waiting[i] && read[i].iter().any(|&j| waiting[j]))
        {
            waiting[index] = true;
        }
        let called = (0..steps.len()).filter(|&i| !waiting[i] && steps[i].is_called(name));
        (*name, called.collect::<Vec<_>>())
    });
    let called: BTreeMap<_, _> = called.collect();
    loop {
        let previous = levels.clone();
        let ends: BTreeMap<_, _> = (called.iter())
            .map(|(name, steps)| (*name, steps.iter().map(|&i| levels[i] + 1).max()))
            .collect();
        for (index, step) in steps.iter().enumerate() {
            let named = step.waits_for.iter().filter_map(|name| ends[name]);
            let read = read[index].iter().map(|&i| levels[i]);
            levels[index] = named.chain(read).fold(levels[index], usize::max);
        }
        if levels == previous {
            return Ok(levels);
        }
        // Without a cycle, each name adds at most one stage.
        let blocked = steps.iter().zip(&levels);
        let blocked = blocked.filter(|(_, level)| **level > names.len());
        let blocked: Vec<_> = blocked.map(|(step, _)| *step).collect();
        if !blocked.is_empty() {
            return Err(cycle(&blocked));
        }
    }
}

fn cycle(steps: &[&CodegenStep]) -> String {
    let names: Vec<_> = steps.iter().map(|step| step_label(step)).collect();
    format!(
        "code generation has a cycle among jobs: {}",
        names.join(", ")
    )
}

/// The steps of one stage, each with the earlier steps whose outputs it reads.
type StageSteps<'a> = Vec<(&'a CodegenStep, Vec<usize>)>;

fn order_stage<'a>(
    steps: impl Iterator<Item = &'a CodegenStep> + Clone,
) -> Result<StageSteps<'a>, String> {
    let read = read_steps(steps.clone()).map(Vec::from_iter);
    let ordered: Vec<_> = steps.zip(read).collect();
    let graph = TaskGraph::new(ordered.clone());
    let blocked = graph.blocked();
    if blocked.is_empty() {
        return Ok(ordered);
    }
    let blocked = blocked.into_iter().map(|index| graph.tasks()[index]);
    Err(cycle(&blocked.collect::<Vec<_>>()))
}

fn run_stage(steps: &StageSteps, opts: &Options) -> Result<usize, String> {
    enum Task<'a> {
        Run(Job),
        /// Check whether it is stale once its inputs have been generated.
        Check(&'a CodegenStep),
    }
    let mut freshness = super::Freshness::default();
    let mut positions = HashMap::new();
    let mut tasks = Vec::new();
    for (index, (step, earlier)) in steps.iter().enumerate() {
        // Nothing changes the inputs if all earlier steps are up to date.
        let ready = |i: &usize| *i < index && !positions.contains_key(i);
        let task = if earlier.iter().all(ready) {
            let Some(job) = generation_job(opts, step, &mut freshness) else {
                continue;
            };
            Task::Run(job)
        } else {
            Task::Check(step)
        };
        positions.insert(index, tasks.len());
        tasks.push((task, earlier));
    }
    let tasks = tasks
        .into_iter()
        .map(|(task, earlier)| {
            let earlier = earlier.iter().filter_map(|index| positions.get(index));
            (task, earlier.copied().collect())
        })
        .collect();
    let runner = JobRunner::new(opts, None);
    TaskGraph::new(tasks).run(opts.jobs, |task| {
        let job = match task {
            Task::Run(job) => Some(job),
            Task::Check(step) => generation_job(opts, step, &mut super::Freshness::default()),
        };
        job.is_none_or(|job| runner.run(job))
    });
    runner.finish()
}

fn step_label(step: &CodegenStep) -> String {
    format!("{} {}", step.label, step.input.display())
}

/// Read the previous depfile when planning, and the newly written one when
/// recording the command. Both must include the same declared inputs.
pub(super) struct GeneratorInputs {
    pub(super) declared: Vec<PathBuf>,
    pub(super) depfile: Option<(DepfileFormat, PathBuf)>,
}

impl GeneratorInputs {
    pub(super) fn paths(&self) -> Result<Cow<'_, [PathBuf]>, String> {
        let Some((format, path)) = &self.depfile else {
            return Ok(Cow::Borrowed(&self.declared));
        };
        let contents = generated::read_text(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut inputs = self.declared.clone();
        let paths = format.paths(&contents);
        inputs.extend(paths.ok_or_else(|| {
            let program = format!("{format:?}").to_lowercase();
            format!("invalid {program} dependency file {}", path.display())
        })?);
        Ok(Cow::Owned(inputs))
    }
}

fn generation_job(
    opts: &Options,
    s: &CodegenStep,
    freshness: &mut super::Freshness,
) -> Option<Job> {
    let inputs = GeneratorInputs {
        declared: s.inputs.clone(),
        depfile: s.depfile.clone().map(|path| (s.depfile_format, path)),
    };
    match inputs.paths() {
        Err(reason) => opts.explain_rebuild(&s.output, reason),
        Ok(paths) if freshness.step_up_to_date(opts, s, &paths) => {
            if !s.track_auxiliary
                || auxiliary_outputs(&s.output)
                    .is_some_and(|paths| paths.iter().all(|path| path.is_file()))
            {
                return None;
            }
            opts.explain_rebuild(&s.output, "missing auxiliary files");
        }
        Ok(_) => {}
    }
    Some(Job {
        verb: "Generating",
        label: step_label(s),
        output: s.output.clone(),
        additional_outputs: s.additional_outputs.clone(),
        cmd: s.cmd.clone(),
        stdout: s.stdout,
        track_auxiliary: s.track_auxiliary,
        inputs: Some(inputs),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(name: &str, reads: &str, writes: &str) -> CodegenStep {
        CodegenStep::command("copy", "cp", name, writes).dependencies([reads.into()])
    }

    #[test]
    fn steps_wait_for_the_outputs_they_read() {
        let steps = [
            step("late", "gen/a.h", "gen/b.h"),
            step("early", "a.txt", "gen/a.txt").also_writes("gen/a.h"),
            // Rewriting its own input does not make a step wait for itself.
            step("alone", "gen/c.h", "gen/c.h"),
        ];
        let earlier: Vec<_> = order_stage(steps.iter())
            .unwrap()
            .into_iter()
            .map(|(_, earlier)| earlier)
            .collect();
        assert_eq!(earlier, [vec![1], vec![], vec![]]);

        let cycle = [step("one", "b", "a"), step("two", "a", "b")];
        assert_eq!(
            order_stage(cycle.iter()).unwrap_err(),
            "code generation has a cycle among jobs: copy one, copy two"
        );
    }

    #[test]
    fn steps_wait_for_others_by_name() {
        let named = |name: &str, reads: &str, writes: &str, after: &[&str]| {
            CodegenStep::command(name.to_owned(), "cp", name, writes)
                .dependencies([reads.into()])
                .waits_for(after.iter().map(|name| (*name).to_owned()))
        };
        let steps = [
            named("moc", "main.cpp", "gen/main.moc", &["headers", "moc"]),
            named("moc", "a.h", "gen/moc_a.cpp", &["headers"]).also_writes("gen/a.json"),
            // It writes more than sources, but reads what moc wrote.
            named("collect", "gen/a.json", "gen/all.json", &[]),
            named("uic", "a.ui", "gen/ui_a.h", &[]),
            // Only a source, and no command has this name.
            named("rcc", "a.qrc", "gen/qrc_a.cpp", &["unused"]),
        ];
        let levels = |steps: &[CodegenStep]| levels(&steps.iter().collect::<Vec<_>>());
        assert_eq!(levels(&steps).unwrap(), [2, 1, 1, 0, 0]);

        let cycle = [
            named("one", "a", "b", &["two"]),
            named("two", "c", "d", &["one"]),
            named("other", "e", "f", &[]),
        ];
        assert_eq!(
            levels(&cycle).unwrap_err(),
            "code generation has a cycle among jobs: one one, two two"
        );
    }
}
