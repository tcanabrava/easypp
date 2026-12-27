//! KConfig code generation.
use crate::codegen::{Context, Host, Input, Plan, Role, Tool, has_extension};
use std::fs;
use std::path::{Path, PathBuf};

/// A `.kcfgc` file and the schema it names.
#[derive(Clone, Debug)]
pub struct Config {
    pub path: PathBuf,
    schema: PathBuf,
}

pub(crate) fn discover(files: &[PathBuf]) -> Result<Vec<Config>, String> {
    files
        .iter()
        .filter(|file| has_extension(file, "kcfgc"))
        .map(|path| {
            let schema = kconfig_schema(path)?;
            let path = path.clone();
            Ok(Config { path, schema })
        })
        .collect()
}

/// Resolve File= relative to the .kcfgc, as KConfig's build integration does.
fn kconfig_schema(config: &Path) -> Result<PathBuf, String> {
    let text = fs::read_to_string(config).map_err(|e| format!("{}: {e}", config.display()))?;
    let file = text
        .lines()
        .filter_map(|l| l.trim().split_once('='))
        .find_map(|(k, v)| (k.trim() == "File").then(|| v.trim()))
        .ok_or_else(|| format!("{}: missing File= schema", config.display()))?;
    let schema = config.parent().unwrap_or(Path::new(".")).join(file);
    if !schema.is_file() {
        return Err(format!(
            "{}: KConfig schema {} does not exist",
            config.display(),
            schema.display()
        ));
    }
    Ok(schema)
}

impl Input for Config {
    const TOOLS: &[Tool] = &[Tool::KConfigCompiler, Tool::Moc];

    fn path(&self) -> &Path {
        &self.path
    }

    fn label(&self) -> String {
        let name = self.path.file_name().unwrap().to_string_lossy();
        format!("kconfig {name}")
    }
}

impl Config {
    /// `name.kcfgc` gives `name.cpp` and `name.h`, and moc for the header, which
    /// KConfig includes itself when it generates a Q_OBJECT class. CMake exports
    /// use KConfig's own CMake function instead.
    pub(crate) fn plan(&self, plan: &mut Plan, ctx: &Context) {
        let dir = ctx.gen_dir;
        let base = self.path.file_stem().unwrap().to_string_lossy();
        let header = dir.join(format!("{base}.h"));
        let source = dir.join(format!("{base}.cpp"));
        plan.push(
            ctx.step(Tool::KConfigCompiler, &self.path, &source)
                .label("kconfig")
                .role(Role::Source)
                .depends_on(&self.schema)
                .also_writes(&header)
                .arg(&self.schema)
                .arg_input()
                .arg("-d")
                .arg(dir),
        );
        plan.steps
            .extend(ctx.moc(&header, dir.join(format!("moc_{base}.cpp"))));
    }
}
