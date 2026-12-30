//! `easypp options`: show, explain and remember the choices of a project.

use easypp_build::project::{self, BuildSelection, Generation, Project};
use easypp_core::{
    layout,
    options::Options,
    project_config::{self, Description, Origin, Setting},
    ui,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn list(items: impl IntoIterator<Item = impl ToString>) -> String {
    let items: Vec<_> = items.into_iter().map(|item| item.to_string()).collect();
    items.join(", ")
}

/// Why an option has its value, unless that is obvious.
fn reason(option: &Description) -> Option<String> {
    let reason = match option.origin {
        Origin::Default => return None,
        Origin::Saved => "saved",
        Origin::CommandLine => "from the command line",
    };
    Some(format!("{reason}, the default is {}", option.default))
}

fn is_choice(option: &Description) -> bool {
    matches!(option.default, Setting::Choice(_))
}

pub fn warn_outdated(opts: &Options) {
    for message in &opts.selected().outdated {
        ui::warn(message);
    }
}

fn warn_unused(option: &Description) {
    let macros: BTreeSet<_> = option.macros().collect();
    ui::warn(&format!(
        "option {:?} changes nothing, because no file uses {}",
        option.name,
        macros.into_iter().collect::<Vec<_>>().join(" or ")
    ));
}

/// A build with an option that has no effect is most likely a misspelled macro.
pub fn warn_without_effect(root: &Path, opts: &Options) -> Result<(), String> {
    let options = project_config::describe(root, opts.selected())?;
    let usage = project_config::usage(root, &options, opts.jobs)?;
    options
        .iter()
        .filter(|option| option.setting != option.default && usage.is_unused(&option.name))
        .for_each(warn_unused);
    Ok(())
}

pub fn save(root: &Path, opts: &mut Options, name: &str, value: &str) -> Result<(), String> {
    let setting = project_config::save(root, &root.join(opts.environment_dir()), name, value)?;
    let environment = match opts.named_environment() {
        Some(environment) => format!(" in environment {environment}"),
        None => String::new(),
    };
    // Two options can only move to another package one after the other.
    if let Err(conflict) = opts.select_options(root) {
        ui::status("Saved", &format!("{name} = {setting}{environment}"));
        ui::warn(&format!(
            "{conflict}. Change one of them before the next build"
        ));
        return Ok(());
    }
    let options = project_config::describe(root, opts.selected())?;
    let usage = project_config::usage(root, &options, opts.jobs)?;
    let option = options.iter().find(|option| option.name == name);
    if option.is_some_and(|option| option.setting == option.default) {
        ui::status(
            "Reset",
            &format!("{name} to its default, {setting}{environment}"),
        );
    } else {
        ui::status("Saved", &format!("{name} = {setting}{environment}"));
    }
    if let Some(option) = option.filter(|option| usage.is_unused(&option.name)) {
        warn_unused(option);
    }
    Ok(())
}

/// The options of source dependencies, which belong to their own projects.
fn show_dependencies(root: &Path, opts: &mut Options) -> Result<(), String> {
    let copies = root.join(project_config::MANAGED_SOURCES);
    let configuration = project_config::read_with_libraries(root, true)?;
    let mut missing = (configuration.dependencies.sources.keys())
        .filter(|name| !copies.join(name).is_dir())
        .peekable();
    if missing.peek().is_some() {
        println!(
            "\nRun `easypp deps install` to see the options of {}.",
            list(missing)
        );
        return Ok(());
    }
    opts.select_dependencies(&configuration)?;
    for dependency in &opts.selected().dependencies {
        println!("\nOptions of {}:", dependency.name);
        let names = dependency.settings.keys().map(String::len).max();
        for (name, setting) in &dependency.settings {
            let asked = match dependency.asked.get(name) {
                Some(from) => format!("  (asked for by {})", list(from)),
                None => String::new(),
            };
            println!("  {name:0$}  {setting}{asked}", names.unwrap_or(0));
        }
    }
    Ok(())
}

pub fn show(root: &Path, opts: &mut Options) -> Result<(), String> {
    let options = project_config::describe(root, opts.selected())?;
    let usage = project_config::usage(root, &options, opts.jobs)?;
    if let Some(environment) = opts.named_environment() {
        println!("environment: {environment}\n");
    }
    if options.is_empty() {
        println!(
            "This project declares no options in {}.",
            project_config::FILE
        );
    } else {
        let width = |text: fn(&Description) -> String| {
            options.iter().map(|o| text(o).len()).max().unwrap_or(0)
        };
        let names = width(|option| option.name.clone());
        let values = width(|option| option.setting.to_string());
        for option in &options {
            let notes: Vec<_> = (option.about.clone().into_iter())
                .chain(is_choice(option).then(|| format!("[{}]", list(&option.values))))
                .chain(reason(option).map(|reason| format!("({reason})")))
                .collect();
            let line = format!(
                "  {:names$}  {:values$}  {}",
                option.name,
                option.setting.to_string(),
                notes.join(" ")
            );
            println!("{}", line.trim_end());
        }
        println!(
            "\nRun `easypp options NAME` for details, or `easypp options NAME VALUE` to change one for this project."
        );
    }
    show_dependencies(root, opts)?;
    warn_outdated(opts);
    for option in options.iter().filter(|o| usage.is_unused(&o.name)) {
        warn_unused(option);
    }
    for header in &usage.missing_headers {
        ui::warn(&format!(
            "no file includes <{header}>, which an option takes from a package. Write it as in the #include"
        ));
    }
    // The code can also test an option of a dependency.
    let declared = &opts.known().options;
    let undeclared = usage.undeclared.iter();
    for (name, (file, line)) in undeclared.filter(|(name, _)| !declared.contains_key(*name)) {
        let option = name["WITH_".len()..].to_ascii_lowercase();
        ui::warn(&format!(
            "{}:{line} tests {name}, which no option defines. Add `{option} = false` to [options] in {} to offer it",
            file.display(),
            project_config::FILE
        ));
    }
    // Without its generated files, a library can look unused.
    if !options.is_empty() && !project::has_generator(root)? {
        let configuration = project_config::read(root)?;
        for kept in configuration.kept_by_tests(root, opts)? {
            ui::warn(&format!(
                "{} is still built, but only {} it. Add the test to the paths of the option to skip both",
                kept.library,
                match kept.tests.as_slice() {
                    [test] => format!("{} uses", test.display()),
                    tests => format!("{} use", list(tests.iter().map(|test| test.display()))),
                }
            ));
        }
    }
    Ok(())
}

/// What is built and used with one value of an option.
type Contents = BTreeMap<&'static str, BTreeSet<String>>;

fn contents(project: &Project) -> Contents {
    let targets = |targets: &[project::Target]| targets.iter().map(|t| t.name.clone()).collect();
    BTreeMap::from([
        ("programs", targets(&project.bins)),
        ("tests", targets(&project.tests)),
        ("libraries", project.libs.keys().cloned().collect()),
        (
            "packages",
            (project.system_dependencies())
                .map(|package| package.label())
                .collect(),
        ),
    ])
}

/// Explains one option by comparing the project with each of its values.
pub fn explain(
    root: &Path,
    opts: &mut Options,
    project: &Project,
    name: &str,
) -> Result<(), String> {
    let options = project_config::describe(root, opts.selected())?;
    let usage = project_config::usage(root, &options, opts.jobs)?;
    let option = options
        .iter()
        .find(|option| option.name == name)
        .ok_or_else(|| project_config::unknown_option(root, name))?;
    warn_outdated(opts);

    let configuration = project_config::read_with_libraries(root, true)?;
    let mut results = Vec::new();
    for value in &option.values {
        let result = if *value == option.setting {
            Ok(contents(project))
        } else {
            // Keep the other options as they are now.
            let settings = options.iter().map(|other| {
                let setting = if other.name == name {
                    value
                } else {
                    &other.setting
                };
                setting.argument(&other.name)
            });
            opts.with.clear();
            opts.without.clear();
            for argument in settings {
                if let Some(argument) = argument.strip_prefix("--with=") {
                    opts.with.push(argument.into());
                } else if let Some(argument) = argument.strip_prefix("--without=") {
                    opts.without.push(argument.into());
                }
            }
            opts.select_options(root)
                .and_then(|()| opts.select_dependencies(&configuration))
                .and_then(|()| {
                    project::load_selected(root, opts, &BuildSelection::USERSPACE, Generation::Skip)
                })
                .map(|project| contents(&project))
        };
        results.push((value, result));
    }
    // Everything that each value has in common does not depend on the option.
    let common = (results.iter())
        .filter_map(|(_, result)| result.as_ref().ok().cloned())
        .reduce(|mut common, other| {
            for (kind, names) in &mut common {
                names.retain(|name| other[kind].contains(name));
            }
            common
        })
        .unwrap_or_default();

    match &option.about {
        Some(about) => println!("{name}: {about}\n"),
        None => println!("{name}\n"),
    }
    let reason = reason(option).unwrap_or_else(|| "the default".into());
    println!("  value: {} ({reason})", option.setting);
    match usage.files.get(name) {
        Some(files) if !files.is_empty() => {
            println!(
                "  used in: {}",
                list(files.iter().map(|file| file.display()))
            );
        }
        _ if usage.is_unused(name) => println!("  used in: no file"),
        _ => {}
    }
    for (value, result) in &results {
        let mut lines = Vec::new();
        for (setting, define) in &option.defines {
            if setting == *value {
                lines.push(format!("defines {define}"));
            }
        }
        for (setting, path) in &option.paths {
            if setting == *value {
                lines.push(format!("only here: {path}"));
            }
        }
        for (setting, path) in &option.cuda_sources {
            if setting == *value {
                lines.push(format!("compiles as CUDA: {path}"));
            }
        }
        for (setting, header, package) in &option.headers {
            if setting == *value {
                lines.push(format!("takes <{header}> from {package}"));
            }
        }
        match result {
            Ok(contents) => {
                for (kind, names) in contents {
                    let mut own = names.difference(&common[kind]).peekable();
                    if own.peek().is_some() {
                        lines.push(format!("{kind}: {}", list(own)));
                    }
                }
            }
            Err(error) => lines.push(format!("cannot be built: {error}")),
        }
        if !lines.is_empty() {
            println!("\n  {name} = {value}\n    {}", lines.join("\n    "));
        }
    }
    if project::has_generator(root)? {
        println!(
            "\n{} did not run, so everything that its files could use is included.",
            layout::GENERATOR_SCRIPT
        );
    }
    Ok(())
}
