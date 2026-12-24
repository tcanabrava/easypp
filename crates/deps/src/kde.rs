//! KConfig code generation.
use crate::codegen::{Context, Plan, Role, Step, Tool};
use std::fs;
use std::path::{Path, PathBuf};

/// Resolve File= relative to the .kcfgc, as KConfig's build integration does.
pub fn kconfig_schema(config: &Path) -> Result<PathBuf, String> {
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

/// `name.kcfgc` gives `name.cpp` and `name.h`, and moc for the header, which
/// KConfig includes itself when it generates a Q_OBJECT class.
pub(crate) fn plan_kconfig(plan: &mut Plan, configs: &[PathBuf], ctx: &Context) {
    for config in configs {
        let schema = kconfig_schema(config).expect("validated KConfig input");
        let base = config.file_stem().unwrap().to_string_lossy();
        let header = ctx.gen_dir.join(format!("{base}.h"));
        let compiler = ctx.tools.path(Tool::KConfigCompiler);
        plan.push(
            Step::new(
                "kconfig",
                compiler,
                config,
                ctx.gen_dir.join(format!("{base}.cpp")),
            )
            .role(Role::Source)
            .depends_on(&schema)
            .also_writes(&header)
            .arg(&schema)
            .arg(config)
            .arg("-d")
            .arg(ctx.gen_dir),
        );
        let moc = ctx.gen_dir.join(format!("moc_{base}.cpp"));
        plan.push(crate::qt::moc_step(ctx, &header, moc));
    }
}
