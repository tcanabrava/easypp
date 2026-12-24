//! Build independent static archives after compiling their member objects.

use super::compile::compile_flags;
use super::{BuildPlan, Step, archive_path, object_path, path_str, run_step, up_to_date};
use easypp_core::{parallel, process, source::Lang, toolchain, ui};
use std::sync::Mutex;

/// The archiver for a library with GCC link-time optimization objects.
fn lto_archiver(plan: &BuildPlan<'_>, library: &str) -> Option<String> {
    let component = &plan.libs[library];
    plan.archive_sources(library).find_map(|source| {
        let flags = compile_flags(plan.project, plan.opts, source, component.cflags(source));
        let lto = toolchain::expanded_compile_flags(&flags)
            .iter()
            .rfind(|flag| *flag == "-flto" || *flag == "-fno-lto" || flag.starts_with("-flto="))
            .is_some_and(|flag| flag != "-fno-lto");
        lto.then(|| toolchain::gcc_lto_archiver(plan.opts, Lang::of(source)?))?
    })
}

pub(super) fn build(plan: &BuildPlan<'_>, libraries: &[&str]) -> Result<usize, String> {
    let opts = plan.opts;
    let ar = if process::in_path("llvm-ar") {
        "llvm-ar"
    } else {
        "ar"
    };
    // An archive only reads its own objects, even when the library depends
    // on other libraries. Dependency order matters when consumers link.
    let jobs: Vec<_> = libraries
        .iter()
        .filter_map(|&name| {
            if !plan.libs[name].produces_library(opts) {
                return None;
            }
            let output = archive_path(opts, name);
            let objects: Vec<_> = plan
                .archive_sources(name)
                .map(|src| object_path(opts, src))
                .collect();
            let ar = lto_archiver(plan, name).unwrap_or_else(|| ar.to_owned());
            let mut command = vec![ar, "rcs".into(), path_str(&output)];
            command.extend(objects.iter().map(|path| path_str(path)));
            (!up_to_date(opts, &output, &[], &command, &objects))
                .then_some((name, output, command, objects))
        })
        .collect();
    let count = jobs.len();
    let failure = Mutex::new(None);
    parallel::for_each_while(
        jobs.into_iter(),
        opts.jobs,
        || failure.lock().unwrap().is_none(),
        |(name, output, command, objects)| {
            ui::status("Archiving", &format!("lib{name}.a"));
            if let Err(error) =
                run_step(&output, &[], &command, opts, Step::Archive, Some(&objects))
            {
                failure.lock().unwrap().get_or_insert(error);
            }
        },
    );
    failure.into_inner().unwrap().map_or(Ok(count), Err)
}
