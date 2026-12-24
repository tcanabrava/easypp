//! Random edits to a small project, checked after every incremental build.
//!
//! The model knows what the program must print, so a stale object, library or
//! executable shows up as a wrong number. Run more edits, or another sequence:
//! `EASYPP_STRESS_SEED=7 EASYPP_STRESS_STEPS=300 cargo test --release --test cli random_edits`

use super::support::*;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::{Duration, SystemTime};

struct Random(u64);

impl Random {
    /// SplitMix64: well distributed even for small consecutive seeds.
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((value ^ (value >> 31)) % limit as u64) as usize
    }
}

struct Library {
    name: String,
    /// A constant in the public header, compiled into every file that includes it.
    public: usize,
    /// The same, in a header that the public one includes only when it exists.
    optional: Option<usize>,
    /// A constant in a header that only this library includes.
    private: usize,
    /// More source files, each with its own number.
    parts: BTreeMap<String, usize>,
    /// Libraries from earlier in the list, so that no cycle can appear.
    uses: Vec<String>,
}

#[derive(Default)]
struct Model {
    libraries: Vec<Library>,
    /// Number passed to every compilation with `-DBIAS`.
    bias: usize,
    shared: bool,
    names: usize,
}

impl Model {
    fn name(&mut self, prefix: &str) -> String {
        self.names += 1;
        format!("{prefix}{}", self.names)
    }

    fn add_library(&mut self, random: &mut Random) {
        let uses = self
            .libraries
            .iter()
            .filter(|_| random.below(2) == 0)
            .map(|library| library.name.clone())
            .collect();
        let name = self.name("lib");
        self.libraries.push(Library {
            name,
            public: random.below(1000),
            optional: None,
            private: random.below(1000),
            parts: BTreeMap::new(),
            uses,
        });
    }

    /// Applies one edit and describes it.
    fn edit(&mut self, random: &mut Random) -> &'static str {
        let index = random.below(self.libraries.len());
        let number = random.below(1000);
        let part = self.name("part");
        let earlier = random.below(index.max(1));
        let earlier = (index > 0).then(|| self.libraries[earlier].name.clone());
        let library = &mut self.libraries[index];
        match random.below(12) {
            0 => {
                library.public = number;
                "public header"
            }
            1 | 2 => {
                library.optional = library.optional.xor(Some(number));
                "optional header"
            }
            3 => {
                library.private = number;
                "private header"
            }
            4 => {
                library.parts.insert(part, number);
                "new source"
            }
            5 => {
                library.parts.pop_first();
                "removed source"
            }
            6 => {
                if let Some((_, number)) = library.parts.pop_first() {
                    library.parts.insert(part, number);
                }
                "renamed source"
            }
            7 => {
                if let Some(earlier) = earlier {
                    match library.uses.iter().position(|name| *name == earlier) {
                        Some(position) => _ = library.uses.remove(position),
                        None => library.uses.push(earlier),
                    }
                }
                "library dependency"
            }
            8 => {
                let new = self.name("lib");
                let old = std::mem::replace(&mut self.libraries[index].name, new.clone());
                for name in self.libraries.iter_mut().flat_map(|lib| &mut lib.uses) {
                    if *name == old {
                        name.clone_from(&new);
                    }
                }
                "renamed library"
            }
            9 => {
                if self.libraries.len() < 6 {
                    self.add_library(random);
                } else {
                    let removed = self.libraries.remove(index).name;
                    for library in &mut self.libraries {
                        library.uses.retain(|name| *name != removed);
                    }
                }
                "new or removed library"
            }
            10 => {
                self.bias = number;
                "compiler flag"
            }
            _ => {
                self.shared = !self.shared;
                "linkage"
            }
        }
    }

    fn files(&self) -> BTreeMap<String, String> {
        let mut files = BTreeMap::new();
        let include = |code: &mut String, name: &str| {
            writeln!(code, "#include \"{name}/{name}.hpp\"").unwrap();
        };
        let mut program = String::from("#include <cstdio>\n");
        let mut total = String::from("BIAS");
        for library in &self.libraries {
            let name = &library.name;
            let dir = format!("src/libs/{name}");
            include(&mut program, name);
            write!(total, " + {name}() + public_{name} + optional_{name}").unwrap();
            files.insert(
                format!("{dir}/{name}.hpp"),
                format!(
                    "#pragma once\n#if __has_include(\"{name}/optional.hpp\")\n\
                     #include \"{name}/optional.hpp\"\n#else\n\
                     inline constexpr int optional_{name} = 0;\n#endif\n\
                     inline constexpr int public_{name} = {};\nint {name}();\n",
                    library.public
                ),
            );
            if let Some(number) = library.optional {
                files.insert(
                    format!("{dir}/optional.hpp"),
                    format!("#pragma once\ninline constexpr int optional_{name} = {number};\n"),
                );
            }
            files.insert(
                format!("{dir}/detail/private.hpp"),
                format!("#pragma once\n#define PRIVATE {}\n", library.private),
            );
            let mut code = String::from("#include \"detail/private.hpp\"\n");
            let mut sum = String::from("PRIVATE + BIAS");
            include(&mut code, name);
            for other in &library.uses {
                include(&mut code, other);
                write!(sum, " + {other}() + public_{other} + optional_{other}").unwrap();
            }
            for (part, number) in &library.parts {
                writeln!(code, "int {part}();").unwrap();
                write!(sum, " + {part}()").unwrap();
                files.insert(
                    format!("{dir}/{part}.cpp"),
                    format!(
                        "#include \"detail/private.hpp\"\nint {part}();\n\
                         int {part}() {{ return {number} + PRIVATE; }}\n"
                    ),
                );
            }
            writeln!(code, "int {name}() {{ return {sum}; }}").unwrap();
            files.insert(format!("{dir}/{name}.cpp"), code);
        }
        writeln!(program, "int main() {{ std::printf(\"%d\\n\", {total}); }}").unwrap();
        files.insert("src/bin/app.cpp".into(), program);
        files
    }

    /// The number the program must print.
    fn expected(&self) -> usize {
        // Every library only uses earlier ones.
        let mut results = BTreeMap::new();
        let mut total = self.bias;
        for library in &self.libraries {
            let parts: usize = library.parts.values().map(|n| n + library.private).sum();
            let used: usize = library.uses.iter().map(|name| results[name.as_str()]).sum();
            let result = library.private + self.bias + parts + used;
            let visible = result + library.public + library.optional.unwrap_or(0);
            results.insert(library.name.as_str(), visible);
            total += visible;
        }
        total
    }

    fn build(&self, project: &Project) -> String {
        let out = Command::new(easypp())
            .args(["build", "--release", "--no-provision", "--explain"])
            .args(["--linkage", if self.shared { "shared" } else { "static" }])
            .env("CXXFLAGS", format!("-DBIAS={}", self.bias))
            .current_dir(&project.dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    }

    fn program(&self, project: &Project) -> PathBuf {
        let linkage = if self.shared { "build/shared" } else { "build" };
        project.dir.join(linkage).join("release/bin/app")
    }
}

/// Writes only what changed, in one of the ways editors and tools do.
fn save(
    project: &Project,
    files: BTreeMap<String, String>,
    saved: &mut BTreeMap<String, String>,
    random: &mut Random,
) {
    for path in saved.keys().filter(|path| !files.contains_key(*path)) {
        project.remove(path);
        // Leave no empty folder behind, but keep one that still has files.
        let _ = fs::remove_dir(project.dir.join(path).parent().unwrap());
    }
    let way = random.below(3);
    for (path, content) in &files {
        if saved.get(path) == Some(content) {
            continue;
        }
        if way == 0 {
            project.write(path, content);
            continue;
        }
        // Many editors replace the file instead of writing into it.
        let temporary = format!("{path}.new");
        project.write(&temporary, content);
        let temporary = project.dir.join(temporary);
        if way == 2 {
            // Unpacking an archive or restoring a backup brings back old times.
            let old = SystemTime::now() - Duration::from_secs(86_400);
            let file = fs::File::options().write(true).open(&temporary).unwrap();
            file.set_modified(old).unwrap();
        }
        fs::rename(temporary, project.dir.join(path)).unwrap();
    }
    *saved = files;
}

#[test]
fn incremental_builds_follow_random_edits() {
    let setting = |name: &str, default: u64| {
        std::env::var(name).map_or(default, |value| {
            value.parse().unwrap_or_else(|e| panic!("{name}: {e}"))
        })
    };
    let seed = setting("EASYPP_STRESS_SEED", 1);
    let steps = setting("EASYPP_STRESS_STEPS", 25);
    let mut random = Random(seed);
    let mut model = Model::default();
    for _ in 0..3 {
        model.add_library(&mut random);
    }
    let project = Project::temporary("random-edits");
    let mut saved = BTreeMap::new();
    let mut edits = vec!["first build"];
    for step in 0..=steps {
        if step > 0 {
            edits = (0..=random.below(3))
                .map(|_| model.edit(&mut random))
                .collect();
        }
        save(&project, model.files(), &mut saved, &mut random);
        let output = model.build(&project);
        let context = format!("seed {seed}, step {step}, {edits:?} in {:?}", project.dir);
        let out = Command::new(model.program(&project)).output().unwrap();
        assert_eq!(
            text(&out).trim(),
            model.expected().to_string(),
            "stale program after {context}\n{output}"
        );
        let again = model.build(&project);
        assert!(
            !["Compiling", "Archiving", "Linking", "Rebuilding"]
                .iter()
                .any(|work| again.contains(work)),
            "nothing changed, but easypp built again after {context}\n{again}"
        );
    }

    // The incremental program is also the one a clean build would make.
    let clean = Project::temporary("random-edits-clean");
    save(&clean, model.files(), &mut BTreeMap::new(), &mut random);
    model.build(&clean);
    let [incremental, clean] =
        [&project, &clean].map(|project| fs::read(model.program(project)).unwrap());
    assert!(
        incremental == clean,
        "seed {seed} differs from a clean build"
    );
}
