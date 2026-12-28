//! Flex and Bison sources discovered inside a library or executable folder.

use crate::codegen::{self, Host, Role, Step, Tool, arg};
use easypp_core::source::Lang;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

pub fn flags(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Cpp => &["-Wno-error"],
        _ => &[
            "-std=gnu2x",
            "-Wno-unused-function",
            "-Wno-unused-but-set-variable",
            "-Wno-error",
        ],
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Kind {
    Flex,
    Bison,
}

impl Kind {
    pub fn from_path(path: &Path) -> Option<Self> {
        Self::classify(path).map(|(kind, _)| kind)
    }

    pub fn classify(path: &Path) -> Option<(Self, Lang)> {
        match path.extension()?.to_str()? {
            "l" => Some((Self::Flex, Lang::C)),
            "y" => Some((Self::Bison, Lang::C)),
            "ll" | "lpp" => Some((Self::Flex, Lang::Cpp)),
            "yy" | "ypp" => Some((Self::Bison, Lang::Cpp)),
            _ => None,
        }
    }

    fn tool(self) -> Tool {
        match self {
            Self::Flex => Tool::Flex,
            Self::Bison => Tool::Bison,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Input {
    pub path: PathBuf,
    kind: Kind,
    pub lang: Lang,
    stem: String,
    cpp_skeleton: bool,
}

impl Input {
    fn private_output_dir(&self, directory: &Path, stem: &str) -> Option<PathBuf> {
        self.tracks_auxiliary()
            .then(|| directory.join(format!("{stem}.bison")))
    }

    pub fn tracks_auxiliary(&self) -> bool {
        self.kind == Kind::Bison && self.cpp_skeleton
    }

    pub fn step(&self, directory: &Path, host: &dyn Host) -> Step {
        let stem = host.literal(&self.stem);
        let private = self.private_output_dir(directory, &stem);
        let dir = private.as_deref().unwrap_or(directory);
        let suffix = match self.kind {
            Kind::Flex => "lex",
            Kind::Bison => "tab",
        };
        let base = dir.join(format!("{stem}.{suffix}"));
        let cpp = self.lang == Lang::Cpp;
        let output = base.with_added_extension(if cpp { "cpp" } else { "c" });
        let mut step = host
            .step(self.kind.tool(), &host.source(&self.path), &output)
            .role(Role::Source)
            .track_auxiliary(private.is_some())
            .arg_output("-o");
        if self.cpp_skeleton {
            step = step.arg(match self.kind {
                Kind::Flex => "--c++",
                Kind::Bison => "--language=c++",
            });
        }
        let header = base.with_added_extension(if cpp { "hpp" } else { "h" });
        let option = match self.kind {
            Kind::Bison => Some("--defines"),
            Kind::Flex if !self.cpp_skeleton => Some("--header-file"),
            Kind::Flex => None,
        };
        if let Some(option) = option {
            step = step
                .arg(format!("{option}={}", arg(&header)))
                .also_writes(header);
        }
        step.arg("--").arg_input()
    }
}

pub fn discover(files: &[PathBuf]) -> Result<Vec<Input>, String> {
    let mut names = BTreeSet::new();
    let mut inputs = Vec::new();
    for path in files {
        let Some((kind, lang)) = Kind::classify(path) else {
            continue;
        };
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| format!("invalid grammar filename {}", path.display()))?;
        // A C parser or reentrant C scanner can be compiled as C++ without
        // changing its generated interface.
        let cpp_skeleton = if lang == Lang::Cpp {
            let contents =
                fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
            !contents
                .lines()
                .map(str::trim_start)
                .take_while(|line| !line.starts_with("%%"))
                .any(|line| match kind {
                    Kind::Bison => line
                        .strip_prefix("%language")
                        .is_some_and(|lang| lang.trim_start().starts_with("\"c\"")),
                    Kind::Flex => line.strip_prefix("%option").is_some_and(|options| {
                        options
                            .split_whitespace()
                            .any(|option| matches!(option, "reentrant" | "bison-bridge"))
                    }),
                })
        } else {
            false
        };
        if !names.insert((kind, stem, lang == Lang::Cpp)) {
            return Err(format!(
                "{} would generate a duplicate {} source for '{stem}'",
                path.display(),
                kind.tool().name()
            ));
        }
        inputs.push(Input {
            path: path.clone(),
            kind,
            lang,
            stem: stem.to_owned(),
            cpp_skeleton,
        });
    }
    Ok(inputs)
}

pub fn include_dirs(inputs: &[Input], directory: &Path) -> Vec<PathBuf> {
    if inputs.is_empty() {
        return Vec::new();
    }
    std::iter::once(directory.to_path_buf())
        .chain(
            inputs
                .iter()
                .filter_map(|input| input.private_output_dir(directory, &input.stem)),
        )
        .collect()
}

impl codegen::Input for Input {
    fn path(&self) -> &Path {
        &self.path
    }

    fn tools(&self) -> impl Iterator<Item = Tool> {
        std::iter::once(self.kind.tool())
    }
}
