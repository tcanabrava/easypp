//! A record of a successful user-space build for comparing build environments.

use crate::{
    cache::CompilePaths,
    project::{BuildInputs, Kind, Project, Target},
};
use easypp_core::{
    generated, layout, options::Options, process, project_config::Setting, source::Lang, toolchain,
    ui,
};
use easypp_deps::{
    dependency,
    system::{self, SysDep},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const SCHEMA_VERSION: u64 = 1;

#[derive(Clone, Copy)]
pub enum TargetKind<'a> {
    Programs,
    TestBuild {
        binaries: bool,
    },
    Tests {
        args: &'a [String],
        timeout: u64,
        reframe: Option<&'a [PathBuf]>,
    },
}

impl<'a> TargetKind<'a> {
    fn checks(self) -> &'a [PathBuf] {
        match self {
            Self::Tests {
                reframe: Some(files),
                ..
            } => files,
            _ => &[],
        }
    }

    fn filename(self) -> &'static str {
        match self {
            Self::Programs | Self::TestBuild { .. } => "build-report.json",
            Self::Tests { .. } => "test-build-report.json",
        }
    }

    pub fn test_inputs(self, root: &Path) -> Result<TestInputs, String> {
        let files = match self {
            Self::Programs => Value::Null,
            _ => json!(test_files(root, self.checks())?),
        };
        let mut invocation = Value::Null;
        if let Self::Tests {
            args,
            timeout,
            reframe,
        } = self
        {
            invocation = json!({"arguments": args, "timeout_seconds": timeout});
            if reframe.is_some() {
                invocation["backend"] = json!("reframe");
                invocation["reframe"] = reframe_inputs()?;
            }
        }
        Ok(TestInputs { files, invocation })
    }
}

/// Compare both sides of compilation without repeating toolchain discovery.
pub struct TestInputs {
    files: Value,
    invocation: Value,
}

impl TestInputs {
    fn verify(&self, files: &Value, invocation: &Value) -> Result<(), String> {
        compare(&self.files, files, "test_files")
            .and_then(|()| compare(&self.invocation, invocation, "test_invocation"))
            .map_err(|detail| format!("test inputs changed during compilation: {detail}"))
    }

    pub fn recheck(self, kind: TargetKind<'_>, root: &Path) -> Result<(), String> {
        let after = kind.test_inputs(root)?;
        self.verify(&after.files, &after.invocation)
    }
}

pub fn read(path: &Path) -> Result<Value, String> {
    let error = |message| {
        format!(
            "cannot read frozen build report {}: {message}",
            path.display()
        )
    };
    let content = fs::read(path).map_err(|err| error(err.to_string()))?;
    let report: Value = serde_json::from_slice(&content).map_err(|err| error(err.to_string()))?;
    if report["schema_version"].as_u64() != Some(SCHEMA_VERSION) {
        return Err(error(format!("expected schema version {SCHEMA_VERSION}")));
    }
    Ok(report)
}

/// Names the options that differ, before their many consequences do.
pub fn check_options(expected: &Value, opts: &Options) -> Result<(), String> {
    let Some(recorded) = expected.get("options").and_then(Value::as_object) else {
        return Ok(());
    };
    let mut different = Vec::new();
    let mut arguments = Vec::new();
    for (name, setting) in opts.settings() {
        let Some(Ok(before)) = recorded.get(name).map(Setting::deserialize) else {
            continue;
        };
        if before != *setting {
            different.push(format!("option {name:?} is {setting}, not {before}"));
            arguments.push(before.argument(name).replacen('=', " ", 1));
        }
    }
    if different.is_empty() {
        return Ok(());
    }
    Err(format!(
        "frozen build: {}. Repeat the build of the report with {}",
        different.join(", "),
        arguments.join(" ")
    ))
}

pub fn check(
    mut expected: Value,
    project: &Project,
    opts: &Options,
    targets: &[&Target],
    kind: TargetKind<'_>,
) -> Result<TestInputs, String> {
    if let Some(cuda) = &project.cuda
        && cuda.architecture().is_none()
        && project
            .selected_inputs(targets.iter().copied())
            .any(|build| !build.cuda_sources.is_empty())
    {
        return Err("frozen build: select the recorded CUDA architecture with `easypp cuda-arch` before building".into());
    }
    if matches!(kind, TargetKind::TestBuild { .. })
        && let Some(fields) = expected.as_object_mut()
    {
        fields.remove("test_invocation");
    }
    // Older reports preserved file-list order and the spelling of hex pins.
    if let Some(records) = expected
        .get_mut("source_dependencies")
        .and_then(Value::as_object_mut)
    {
        for record in records.values_mut() {
            if let Some(source) = record.get_mut("source")
                && let Ok(spec) =
                    easypp_core::project_config::SourceDependency::deserialize(&*source)
            {
                *source = json!(spec);
            }
        }
    }
    let root = project.root.to_string_lossy();
    let expected = comparable(expected, &root, opts);
    let actual = snapshot(project, opts, targets, kind)?;
    // The post-build check compares paths within this checkout.
    let invocation = actual["test_invocation"].clone();
    let mut actual = comparable(actual, &root, opts);
    compare(&expected, &actual, "").map_err(|detail| format!("frozen build: {detail}"))?;
    Ok(TestInputs {
        files: actual["test_files"].take(),
        invocation,
    })
}

fn comparable(mut report: Value, fallback_root: &str, opts: &Options) -> Value {
    let root = report
        .as_object_mut()
        .and_then(|fields| fields.remove("project_root"))
        .unwrap_or_default();
    let root = root.as_str().unwrap_or(fallback_root);
    // Keep real paths in reports. Only compare verified plugin installations
    // by their declaration and executable instead of tempfile's random suffix.
    let deps = Path::new(root).join(opts.dir()).join("deps");
    let prefixes: Vec<_> = report
        .get("build_plugins")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(name, plugin)| {
            let prefix = Path::new(plugin["prefix"].as_str()?);
            if prefix.parent()? != deps.join(name)
                || !prefix.file_name()?.to_str()?.starts_with("install-")
            {
                return None;
            }
            Some((prefix.to_str()?.to_owned(), format!("<plugin:{name}>")))
        })
        .collect();
    for (prefix, token) in prefixes {
        normalize_paths(&mut report, &prefix, &token);
    }
    if Path::new(root).is_absolute() && root != "/" {
        normalize_paths(&mut report, root, "<checkout>");
    }
    report
}

fn normalize_paths(value: &mut Value, root: &str, replacement: &str) {
    let prefix = format!("{root}/");
    let replacement_prefix = format!("{replacement}/");
    replace_paths(value, root, &prefix, replacement, &replacement_prefix);
}

fn replace_paths(
    value: &mut Value,
    root: &str,
    prefix: &str,
    replacement: &str,
    replacement_prefix: &str,
) {
    let normalize =
        |child: &mut Value| replace_paths(child, root, prefix, replacement, replacement_prefix);
    match value {
        Value::Array(values) => values.iter_mut().for_each(normalize),
        Value::Object(fields) => fields.values_mut().for_each(normalize),
        Value::String(text) => {
            if text.contains(prefix) {
                *text = text.replace(prefix, replacement_prefix);
            }
            // A flag can name the prefix itself, e.g. -L<dir> or
            // -DRESOURCE_ROOT="<dir>". Keep similarly named paths distinct.
            let value = text.strip_suffix('"').unwrap_or(text);
            if let Some(flag) = value.strip_suffix(root)
                && (matches!(flag, "" | "-I" | "-L" | "-R" | "-isystem" | "-iquote")
                    || flag.ends_with(['=', ',', ':', '"']))
            {
                text.replace_range(flag.len()..value.len(), replacement);
            }
        }
        _ => {}
    }
}

fn compare(expected: &Value, actual: &Value, field: &str) -> Result<(), String> {
    match (expected, actual) {
        (Value::Object(expected), Value::Object(actual)) => {
            for (name, value) in actual {
                let path = if field.is_empty() {
                    name.clone()
                } else {
                    format!("{field}.{name}")
                };
                let recorded = expected
                    .get(name)
                    .ok_or_else(|| format!("report is missing {path}"))?;
                compare(recorded, value, &path)?;
            }
            if let Some(name) = expected.keys().find(|name| !actual.contains_key(*name)) {
                return Err(format!("unexpected report field {name}"));
            }
        }
        (Value::Array(expected), Value::Array(actual)) => {
            if expected.len() != actual.len() {
                return Err(format!(
                    "{field} has {} entries, expected {}",
                    actual.len(),
                    expected.len()
                ));
            }
            for (i, (recorded, value)) in expected.iter().zip(actual).enumerate() {
                compare(recorded, value, &format!("{field}[{i}]"))?;
            }
        }
        _ if expected != actual => {
            return Err(format!(
                "{field} differs (expected {expected}, found {actual})"
            ));
        }
        _ => {}
    }
    Ok(())
}

pub fn write(
    project: &Project,
    opts: &Options,
    targets: &[&Target],
    kind: TargetKind<'_>,
    before: TestInputs,
) -> Result<(), String> {
    let report = snapshot(project, opts, targets, kind)?;
    before.verify(&report["test_files"], &report["test_invocation"])?;
    let path = opts.dir().join(kind.filename());
    let error = |error| format!("cannot write {}: {error}", path.display());
    let content = format!("{report:#}\n");
    fs::create_dir_all(opts.dir()).map_err(error)?;
    generated::publish(&path, &content, true).map_err(error)?;
    ui::status("Wrote", &path.display().to_string());
    Ok(())
}

/// Keep the report's search root, sysroot, forced header order. Read
/// response files only once for all three groups.
fn compile_paths(args: &[String]) -> Vec<PathBuf> {
    let mut paths = CompilePaths::parse(args);
    paths.roots.extend(paths.sysroots);
    paths.roots.extend(paths.forced);
    paths.roots
}

#[test]
fn report_groups_compile_paths_without_reinterpreting_operands() {
    let args = [
        "-include",
        "--sysroot=header",
        "-isysroot/sdk",
        "--imacros=macros",
        "-Iinc",
        "-F",
        "lib",
    ];
    assert_eq!(
        compile_paths(&args.map(str::to_owned)),
        ["inc", "lib", "/sdk", "--sysroot=header", "macros"].map(PathBuf::from)
    );
}

fn link_paths(args: &[String]) -> Vec<PathBuf> {
    let mut paths = system::reported_link_dirs(args);
    paths.extend(CompilePaths::parse(args).sysroots);
    paths
}

#[derive(Default)]
struct SearchPaths {
    redirected: Vec<(PathBuf, PathBuf)>,
    missing: Vec<PathBuf>,
}

/// The same flags can select a different SDK after a symlink switch. Keep
/// the original directory alongside its destination so both can be rebased
/// when comparing reports from two checkouts. A missing path can start
/// providing headers or libraries once created, so record it as well.
/// Generated directories in the build tree appear during the build.
fn search_paths(project: &Project, opts: &Options, targets: &[&Target]) -> SearchPaths {
    let mut dirs = Vec::new();
    for lang in [Lang::C, Lang::Cpp] {
        let args = toolchain::driver(opts, lang).args();
        dirs.extend(compile_paths(args));
        dirs.extend(link_paths(args));
        if opts.cross.is_none() {
            let flags = toolchain::compile_flags(lang).cloned().collect::<Vec<_>>();
            dirs.extend(compile_paths(&flags));
        }
    }
    if opts.cross.is_none() {
        dirs.extend(link_paths(toolchain::link_flags()));
    }
    for build in project.selected_inputs(targets.iter().copied()) {
        dirs.extend(compile_paths(&build.cflags));
        dirs.extend(link_paths(&build.link_flags));
        // The search paths depend on the language and flags, not the filename.
        let mut seen = HashSet::new();
        for (source, lang) in build.compile_inputs() {
            let options: Vec<_> = project.compile_options(source).collect();
            if !seen.insert((lang, options.clone())) {
                continue;
            }
            let mut flags: Vec<_> = options.into_iter().cloned().collect();
            dirs.extend(compile_paths(&flags));
            // A forced include and its search root can come from different
            // layers, for example CFLAGS and a per-source compile rule.
            let mut args = crate::builder::source_flags(
                opts,
                crate::builder::CompileClass::plain(lang),
                &project.system_includes,
                &build.cflags,
            );
            args.append(&mut flags);
            dirs.extend(CompilePaths::for_command(&args, Some(lang)).forced_paths());
        }
    }
    // Keep first-use order. Sorting absolute paths can reorder entries when
    // the checkout moves relative to an external SDK.
    let build_dir = project.root.join(layout::BUILD_DIR);
    let mut seen = BTreeSet::new();
    let mut paths = SearchPaths::default();
    for dir in dirs {
        let path = project.root.join(&dir);
        if !seen.insert(path.clone()) {
            continue;
        }
        match path.canonicalize() {
            Ok(resolved) if resolved != path => paths.redirected.push((dir, resolved)),
            Ok(_) => {}
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && !path.starts_with(&build_dir) =>
            {
                paths.missing.push(dir)
            }
            Err(_) => {}
        }
    }
    paths
}

pub fn snapshot(
    project: &Project,
    opts: &Options,
    targets: &[&Target],
    kind: TargetKind<'_>,
) -> Result<Value, String> {
    let entry = |name: &str, build: &BuildInputs| {
        let mut entry = json!({
            "name": name,
            "project_libraries": build.linked_libs(opts.shared),
            "dependencies": build.system.iter().map(SysDep::label).collect::<Vec<_>>(),
            "compile_flags": build.cflags,
            "link_flags": build.link_flags,
        });
        let promoted: Vec<_> = build
            .cuda_sources
            .iter()
            .filter(|src| Lang::of(src) == Some(Lang::Cpp))
            .collect();
        if !promoted.is_empty() {
            entry["cuda_sources"] = json!(promoted);
        }
        for (source, _) in build.compile_inputs() {
            let options: Vec<_> = project.compile_options(source).collect();
            if !options.is_empty() {
                entry["source_compile_flags"][source.to_string_lossy().as_ref()] = json!(options);
            }
        }
        entry
    };
    let executables = |kind| {
        targets
            .iter()
            .filter(|target| target.kind == kind)
            .map(|target| entry(&target.name, &target.build))
            .collect()
    };
    let dependencies: BTreeSet<_> = project
        .selected_inputs(targets.iter().copied())
        .flat_map(|build| &build.system)
        .collect();
    let environment: BTreeMap<_, _> = toolchain::ENVIRONMENT_VARIABLES
        .iter()
        .chain(
            toolchain::NVCC_ENVIRONMENT
                .iter()
                .filter(|_| project.cuda.is_some()),
        )
        .chain(
            toolchain::HIPCC_ENVIRONMENT
                .iter()
                .filter(|_| project.hip.is_some()),
        )
        .chain(std::iter::once(&toolchain::ENV_FILE_ID))
        .filter_map(|&name| {
            std::env::var_os(name).map(|value| (name, value.to_string_lossy().into_owned()))
        })
        .collect();
    let mut report = json!({
        "schema_version": SCHEMA_VERSION,
        "project_root": project.root.to_string_lossy(),
        "easypp_version": env!("CARGO_PKG_VERSION"),
        "profile": opts.profile(),
        "linkage": if opts.shared { "shared" } else { "static" },
        "sanitizers": opts.sanitizers(),
        "target": opts.cross.as_ref().map_or_else(|| format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS), |target| target.triple.clone()),
        "sysroot": opts.cross.as_ref().and_then(|target| target.sysroot.as_deref()).map(Path::to_string_lossy),
        "compilers": {
            "c": compiler(toolchain::driver(opts, Lang::C).command()),
            "cpp": compiler(toolchain::driver(opts, Lang::Cpp).command()),
            "cuda": project.cuda.as_ref().map(|cuda| compiler(Command::new(&cuda.nvcc))),
        },
        "cuda_architecture": project.cuda.as_ref().and_then(|cuda| cuda.architecture()),
        "toolchain_flags": opts.cross.is_none().then(|| json!({
            "c": toolchain::compile_flags(Lang::C).collect::<Vec<_>>(),
            "cpp": toolchain::compile_flags(Lang::Cpp).collect::<Vec<_>>(),
            "link": toolchain::link_flags(),
        })),
        "toolchain_environment": environment,
        "loaded_modules": toolchain::cluster::loaded_modules(),
    });
    if let Some(hip) = &project.hip {
        report["compilers"]["hip"] = compiler(Command::new(&hip.hipcc));
    }
    if let Some(name) = &opts.environment {
        report["environment"] = json!(name);
    }
    if !opts.settings().is_empty() {
        report["options"] = json!(opts.settings());
    }
    let libraries = &opts.selected().dependencies;
    if !libraries.is_empty() {
        let settings: BTreeMap<_, _> = (libraries.iter())
            .map(|library| (&library.name, &library.settings))
            .collect();
        report["dependency_options"] = json!(settings);
    }
    let responses = project.response_files(opts, targets.iter().copied());
    if !responses.is_empty() {
        report["response_files"] = json!(responses.into_iter().collect::<Vec<_>>());
    }
    let sources = dependency::sources::records(&project.root)?;
    if !sources.is_empty() {
        report["source_dependencies"] = json!(sources);
    }
    let plugins = dependency::plugin_installations();
    if !plugins.is_empty() {
        report["build_plugins"] = json!(plugins);
    }
    let paths = toolchain::resolved_search_paths();
    if !paths.is_empty() {
        report["toolchain_search_paths"] = serde_json::to_value(paths)
            .map_err(|error| format!("cannot record toolchain search paths: {error}"))?;
    }
    let search = search_paths(project, opts, targets);
    if !search.redirected.is_empty() {
        report["redirected_search_paths"] = serde_json::to_value(search.redirected)
            .map_err(|error| format!("cannot record redirected search paths: {error}"))?;
    }
    if !search.missing.is_empty() {
        report["missing_search_paths"] = serde_json::to_value(search.missing)
            .map_err(|error| format!("cannot record missing search paths: {error}"))?;
    }
    if let Some(cluster) = toolchain::cluster::current() {
        report["hpc"] = json!(cluster);
    }
    report["libraries"] = project
        .libs
        .values()
        .map(|lib| entry(&lib.name, &lib.build))
        .collect();
    report["dependencies"] = dependencies
        .into_iter()
        .map(|dep| dependency(dep, opts))
        .collect();
    let mut generators = BTreeMap::<_, BTreeMap<_, _>>::new();
    for input in project
        .selected_inputs(targets.iter().copied())
        .flat_map(|build| &build.codegen.scripted)
        .filter(|input| input.package().is_some())
    {
        let programs = generators.entry(input.script()).or_default();
        let name = input.executable().to_string_lossy();
        programs
            .entry(name)
            .or_insert_with(|| process::program_identity(input.executable()));
    }
    for (script, programs) in generators {
        let digest = generated::digest(script)
            .map_err(|error| format!("cannot hash {}: {error}", script.display()))?;
        report["library_generators"][script.to_string_lossy().as_ref()] =
            json!({"sha256": digest, "programs": programs});
    }
    let catalogs: Vec<_> = project.catalogs().flat_map(|input| input.files()).collect();
    if !catalogs.is_empty() {
        report["gettext"] = json!({
            "msgfmt": process::program_identity("msgfmt"),
            "catalogs": catalogs,
        });
    }
    if let Some(schemas) = project.schemas() {
        report["gsettings"] = json!({
            "glib-compile-schemas": process::program_identity("glib-compile-schemas"),
            "schemas": schemas.files(),
        });
    }
    if matches!(
        kind,
        TargetKind::Programs | TargetKind::TestBuild { binaries: true }
    ) || !kind.checks().is_empty()
    {
        report["programs"] = executables(Kind::Bin);
    }
    if !matches!(kind, TargetKind::Programs) {
        let inputs = kind.test_inputs(&project.root)?;
        report["tests"] = executables(Kind::Test);
        report["test_files"] = inputs.files;
        if !inputs.invocation.is_null() {
            report["test_invocation"] = inputs.invocation;
        }
    }
    Ok(report)
}

// Do not run a site wrapper or import Python settings to verify a frozen run.
fn reframe_inputs() -> Result<Value, String> {
    let runner = process::find_in_path("reframe").ok_or("reframe is missing from PATH")?;
    let record = |path: &Path| -> Result<Value, String> {
        let hash = generated::digest(path)
            .map_err(|e| format!("cannot hash ReFrame input {}: {e}", path.display()))?;
        let path = path.to_str().ok_or("ReFrame input paths must be UTF-8")?;
        Ok(json!({"path": path, "sha256": hash}))
    };
    let mut environment = BTreeMap::new();
    for key in [
        "RFM_SYSTEM",
        "RFM_CONFIG_PATH",
        "RFM_CONFIG_FILES",
        "RFM_CONFIG_FILE",
        "RFM_USER_MODULES",
        "RFM_UNLOAD_MODULES",
        "RFM_PURGE_ENVIRONMENT",
        "RFM_TRAP_JOB_ERRORS",
        "PYTHONPATH",
        "PYTHONHOME",
        "SLURM_MPI_TYPE",
        "OMP_NUM_THREADS",
        "OMP_PROC_BIND",
        "OMP_PLACES",
    ] {
        if let Some(value) = std::env::var_os(key) {
            environment.insert(
                key,
                value
                    .into_string()
                    .map_err(|_| format!("{key} must be UTF-8"))?,
            );
        }
    }
    // ReFrame looks for settings.py before settings.json in each search
    // directory. An empty entry in the file list resets earlier settings.
    let mut files = Vec::new();
    if let Some(dirs) = environment.get("RFM_CONFIG_PATH") {
        for dir in dirs.split(':').filter(|d| !d.is_empty()) {
            for name in ["settings.py", "settings.json"] {
                let path = Path::new(dir).join(name);
                if path
                    .try_exists()
                    .map_err(|e| format!("cannot check {}: {e}", path.display()))?
                {
                    files.push(path);
                    break;
                }
            }
        }
    }
    if let Some(list) = environment
        .get("RFM_CONFIG_FILES")
        .or_else(|| environment.get("RFM_CONFIG_FILE"))
    {
        for file in list.split(':') {
            match file {
                "" => files.clear(),
                "<builtin>" => (),
                _ => files.push(PathBuf::from(file)),
            }
        }
    }
    let config = files
        .iter()
        .map(|p| record(p))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"runner": record(&runner)?, "environment": environment, "config": config}))
}

fn test_files(root: &Path, checks: &[PathBuf]) -> Result<BTreeMap<String, String>, String> {
    let mut files = BTreeMap::new();
    let dir = root.join(layout::TESTS_DIR);
    let portable = (checks.is_empty() || dir.exists()).then(|| layout::walk_checked(&dir));
    // Checks can import helpers dynamically. Include Python files outside
    // easypp/reframe without executing the checks to discover their imports.
    let helpers = (!checks.is_empty()).then(|| {
        let selected = root.join("easypp/reframe");
        layout::walk_checked(&root.join("easypp")).filter(move |entry| match entry {
            Ok(path) => {
                !path.starts_with(&selected) && path.extension().is_some_and(|ext| ext == "py")
            }
            Err(_) => true,
        })
    });
    for path in portable
        .into_iter()
        .flatten()
        .chain(checks.iter().cloned().map(Ok))
        .chain(helpers.into_iter().flatten())
    {
        let path = path.map_err(|error| format!("cannot enumerate test files: {error}"))?;
        let relative = path.strip_prefix(root).map_err(|error| error.to_string())?;
        let name = relative
            .to_str()
            .ok_or_else(|| format!("test file {} has a non-UTF-8 path", relative.display()))?;
        let digest = generated::digest(&path)
            .map_err(|error| format!("cannot hash test file {}: {error}", relative.display()))?;
        files.insert(name.to_owned(), digest);
    }
    Ok(files)
}

fn compiler(mut command: Command) -> Value {
    let program = command.get_program();
    let path = process::program_path(program);
    let mut details = json!({
        "driver": program.to_string_lossy(),
        "path": path.as_ref().map(|path| path.to_string_lossy()),
    });
    let args: Vec<_> = command
        .get_args()
        .map(|arg| arg.to_string_lossy())
        .collect();
    if !args.is_empty() {
        details["arguments"] = json!(args);
    }
    details["version"] = json!(output(command.arg("--version")));
    details
}

fn dependency(dependency: &SysDep, opts: &Options) -> Value {
    let label = dependency.label();
    match dependency {
        SysDep::Pkg(name) => {
            let (version, metadata) = system::package_metadata(name, opts.cross.as_ref());
            let provider = if opts
                .cross
                .as_ref()
                .is_some_and(|target| target.mxe.is_some())
            {
                "mxe"
            } else {
                dependency::provider(name).unwrap_or("pkg-config")
            };
            json!({
                "name": name,
                "label": label,
                "provider": provider.to_ascii_lowercase(),
                "version": version,
                "metadata": metadata,
            })
        }
        SysDep::CMake {
            target, package, ..
        } => json!({
            "name": target, "label": label, "provider": "cmake", "package": package,
            "version": null,
        }),
        SysDep::Lib { name, dir, .. } => json!({
            "name": name, "label": label, "provider": "linker",
            "search_directory": dir.as_ref().map(|dir| dir.to_string_lossy()), "version": null,
        }),
        SysDep::Component {
            package,
            component,
            library,
            include_dir,
        } => json!({
            "name": format!("{package}::{component}"), "label": label,
            "provider": if library.is_some() { "linker" } else { "compiler" },
            "include_directory": include_dir,
            "version": null, "library": library,
        }),
        SysDep::OpenMp | SysDep::CudaRuntime | SysDep::HipRuntime => json!({
            "name": label, "label": label, "provider": "toolchain", "version": null,
        }),
    }
}

fn output(command: &mut Command) -> Option<String> {
    let output = command.output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    (output.status.success() && !text.trim().is_empty()).then(|| text.trim().to_owned())
}
