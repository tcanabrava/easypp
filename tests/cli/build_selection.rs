use super::support::*;

#[test]
fn list_tests_previews_the_filter_without_preparing_a_build() {
    let p = Project::temporary("list-tests");
    p.write("src/tests/alpha.c", "int main(void) { return 0; }\n");
    p.write(
        "src/tests/group/check.cpp",
        "#include <missing_dependency_header.h>\nint main() { return 0; }\n",
    );
    p.write("src/tests/group/helper.h", "");
    p.write("src/tests/support/fixture.txt", "test data\n");
    p.write("conanfile.txt", "[requires]\nmissing-package/1.0\n");
    let list = |args: &[&str]| {
        Command::new(easypp())
            .args(["test", "--list"])
            .args(args)
            .current_dir(p.dir.join("src/tests/group"))
            .env("CC", "/missing-compiler")
            .env("CXX", "/missing-compiler")
            .output()
            .unwrap()
    };
    let output = list(&[]);
    assert!(output.status.success(), "{}", text(&output));
    assert_eq!(output.stdout, b"alpha\ngroup\n");
    let output = list(&["--verbose", "--environment", "local"]);
    assert_eq!(output.stdout, b"alpha\ngroup\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Environment"));
    for args in [
        &["--jobs", "2", "test", "--list"][..],
        &["test", "--list", "--no-sanitize"],
        &["--no-provision", "test", "--list"],
    ] {
        let out = p.run(args);
        assert_eq!(out.status.code(), Some(2), "{}", text(&out));
        assert!(text(&out).contains("does not apply to easypp test --list"));
    }
    let output = list(&["rou"]);
    assert!(output.status.success(), "{}", text(&output));
    assert_eq!(output.stdout, b"group\n");
    let output = list(&["missing"]);
    assert!(output.status.success(), "{}", text(&output));
    assert!(output.stdout.is_empty());
    assert!(text(&output).contains("no tests found matching 'missing'"));
    let output = list(&["--report"]);
    assert!(!output.status.success());
    assert!(text(&output).contains("cannot be used with"));
    assert!(!p.exists("build"));
    assert!(!p.exists("compile_commands.json"));

    p.write("src/tests/alpha.cpp", "int main() { return 0; }\n");
    let output = list(&[]);
    assert!(!output.status.success());
    assert!(text(&output).contains("would both produce an executable named 'alpha'"));
}

#[test]
fn list_tests_checks_the_remaining_inputs_after_exclusions() {
    let p = Project::temporary("list-test-inputs");
    p.write("src/tests/empty/drop.c", "")
        .write("src/tests/empty/helper.h", "")
        .write("src/tests/lexer/only.l", "")
        .write("src/tests/parser/only.ypp", "")
        .write("src/tests/single.c", "")
        .write("src/tests/single/drop.cpp", "")
        .write("easypp.conf", "exclude = ['src/tests/**/drop.*']\n");

    // The excluded folder contents must not create a second 'single'.
    let out = p.run(&["test", "--list"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(out.stdout, b"lexer\nparser\nsingle\n");
    assert!(!p.exists("build"));
}

#[test]
fn test_filter_limits_discovery_and_preserves_unselected_tests() {
    let p = Project::temporary("test-filter");
    let source = "int main(void) { return 0; }\n";
    p.write("src/tests/extra.c", source);
    p.ok(&["build", "--tests", "--release"]);
    p.write("src/tests/extra.cpp", source)
        .write("src/tests/first_score.c", source)
        .write("src/tests/score_two/main.c", source);
    assert_eq!(
        p.ok(&["test", "score", "--list"]).trim(),
        "first_score\nscore_two"
    );
    let result = p.ok(&["test", "score", "--release", "--report"]);
    assert!(result.contains("2 passed"), "{result}");
    assert!(p.exists("build/release/tests/extra"));
    let database = fs::read_to_string(p.dir.join("compile_commands.json")).unwrap();
    assert!(database.contains("src/tests/extra.c"));
    let report = read_json(p.dir.join("build/release/test-build-report.json"));
    assert_eq!(report["tests"].as_array().unwrap().len(), 2);
    for args in [&["test", "extra", "--list"][..], &["test", "--release"]] {
        assert!(
            p.fails(args)
                .contains("would both produce an executable named 'extra'")
        );
    }
}

#[test]
fn build_selects_libraries_programs_and_tests_without_running_them() {
    let p = Project::temporary("build-selection");
    p.write("src/firmware/unknown/placeholder.txt", "");
    p.write("src/kernel-module/placeholder.txt", "");
    p.write(
        "src/libs/helper/helper.c",
        "int helper(void) { return 0; }\n",
    );
    p.write("src/bin/check.cpp", "int main() { return 0; }\n");
    p.write(
        "src/tests/check.cpp",
        "#include <cstdio>\nint main() { if (auto *file = std::fopen(\"test-ran\", \"w\")) std::fclose(file); return 1; }\n",
    );
    p.ok(&["build", "--release", "--libs"]);
    assert!(p.exists("build/release/lib/libhelper.a"));
    assert!(!p.exists("build/release/bin/check"));
    assert!(!p.exists("build/release/tests/check"));
    p.ok(&["build", "--release", "--tests", "--report"]);
    assert!(p.exists("build/release/tests/check"));
    assert!(!p.exists("build/release/bin/check"));
    let report = "build/release/build-report.json";
    assert!(!p.exists("test-ran"));
    p.ok(&["build", "--release", "--tests", "--frozen", report]);
    assert!(!p.exists("test-ran"));
    p.ok(&["build", "--release", "--binaries", "--tests", "--report"]);
    assert!(p.exists("build/release/bin/check"));
    let manifest = read_json(p.dir.join(report));
    assert_eq!(manifest["programs"][0]["name"], "check");
    assert_eq!(manifest["tests"][0]["name"], "check");
    assert!(!p.exists("test-ran"));

    p.fails(&["test", "check", "--release"]);
    assert!(p.exists("test-ran"));

    p.write("src/tests/check.c", "int main(void) { return 0; }\n");
    p.ok(&["build", "--release", "--libs"]);
    p.ok(&["build", "--release", "--binaries"]);
    assert!(p.exists("build/release/tests/check"));
    assert!(
        p.fails(&["build", "--release", "--tests"])
            .contains("would both produce an executable named 'check'")
    );

    p.remove("src/tests/check.c");
    p.write("src/bin/check.c", "int main(void) { return 0; }\n");
    p.ok(&["build", "--release", "--tests"]);
    assert!(p.exists("build/release/bin/check"));

    p.remove("test-ran");
    let output = p.fails(&["test", "check", "--release"]);
    assert!(output.contains("1 failed"), "{output}");
    assert!(p.exists("test-ran"));
}

#[test]
fn selective_cleanup_preserves_outputs_from_unselected_targets() {
    let p = Project::temporary("selective-cleanup");
    p.write(
        "src/libs/helper/helper.c",
        "int helper(void) { return 0; }\n",
    );
    p.write("src/bin/example.c", "int main(void) { return 0; }\n");
    p.write("src/bin/other.c", "int main(void) { return 0; }\n");
    p.write("src/tests/check.c", "int main(void) { return 0; }\n");
    p.ok(&["build", "--release", "--binaries", "--tests"]);
    for path in ["src/libs/helper", "src/bin/example.c", "src/tests/check.c"] {
        p.remove(path);
    }

    p.ok(&["build", "--release", "--binaries"]);
    assert!(!p.exists("build/release/lib/libhelper.a"));
    assert!(!p.exists("build/release/obj/libs/helper/helper.c.o"));
    assert!(!p.exists("build/release/bin/example"));
    assert!(!p.exists("build/release/obj/bin/example.c.o"));
    assert!(p.exists("build/release/bin/other"));
    assert!(p.exists("build/release/tests/check"));
    assert!(p.exists("build/release/obj/tests/check.c.o"));
}

#[test]
fn filtered_rebuild_prunes_only_the_selected_components() {
    if !have("python3") {
        return;
    }
    for (linkage, dir) in [
        ("static", "build/release"),
        ("shared", "build/shared/release"),
    ] {
        let p = Project::temporary("filtered-cleanup");
        p.write("src/libs/helper/helper.h", "int helper(void);\n")
            .write(
                "src/libs/helper/helper.c",
                "int helper(void) { return 0; }\n",
            )
            .write(
                "src/bin/picked/extra.in",
                "int generated(void) { return 1; }\n",
            )
            .write(
                "easypp/generate.py",
                r#"from easypp import generate

@generate("src/bin/picked/*.in", "{stem}.c")
def copy(source, output):
    output.write_bytes(source.read_bytes())
"#,
            );
        let targets = ["bin/picked", "bin/picked-other", "tests/picked"];
        for key in targets {
            p.write(
                &format!("src/{key}/main.c"),
                "#include <helper/helper.h>\nint main(void) { return helper(); }\n",
            )
            .write(
                &format!("src/{key}/extra.c"),
                "int extra(void) { return 0; }\n",
            );
        }
        p.ok(&["build", "-r", "--linkage", linkage, "--binaries", "--tests"]);
        let exists = |path: &str| p.exists(&format!("{dir}/{path}"));
        let generated = "gen/project/src/bin/picked/extra.c";
        assert!(exists(generated));
        assert!(exists(&format!("obj/{generated}.o")));
        for key in targets {
            assert!(exists(&format!("obj/{key}/extra.c.o")));
            p.remove(&format!("src/{key}/extra.c"));
        }
        p.remove("src/bin/picked/extra.in");
        let run = || p.ok(&["run", "-r", "--linkage", linkage, "picked"]);
        assert!(run().contains("Linking"));
        assert!(!exists(generated));
        for component in ["bin/picked", "gen/project/src/bin/picked"] {
            for file in ["extra.c.o", "extra.c.o.d", ".easypp-stamps/extra.c.o"] {
                let path = format!("obj/{component}/{file}");
                assert!(!exists(&path), "{linkage} left {path}");
            }
        }
        let database = fs::read_to_string(p.dir.join("compile_commands.json")).unwrap();
        assert!(!database.contains("extra.c"));
        for key in targets {
            assert!(exists(key));
            assert!(exists(&format!("obj/{key}/main.c.o")));
            assert!(database.contains(&format!("src/{key}/main.c")));
        }
        assert!(exists("obj/tests/picked/extra.c.o"));
        assert!(exists("obj/bin/picked-other/extra.c.o"));
        let repeat = run();
        assert!(
            !repeat.contains("Compiling") && !repeat.contains("Linking"),
            "{repeat}"
        );
        p.ok(&["test", "-r", "--linkage", linkage, "ick"]);
        assert!(!exists("obj/tests/picked/extra.c.o"));
        assert!(exists("obj/bin/picked-other/extra.c.o"));
    }
}

#[test]
fn selective_build_keeps_compile_commands_for_unselected_sources() {
    let p = Project::temporary("selective-compile-commands");
    let library = "src/libs/helper/helper.c";
    let deleted = "src/libs/helper/extra.c";
    let program = "src/bin/check.c";
    let test = "src/tests/check.c";
    p.write(library, "int helper(void) { return 0; }\n");
    p.write(deleted, "int extra(void) { return 0; }\n");
    p.write(program, "int main(void) { return 0; }\n");
    p.write(test, "int main(void) { return 0; }\n");
    let entries = || {
        let contents = fs::read(p.dir.join("compile_commands.json")).unwrap();
        serde_json::from_slice::<Vec<serde_json::Value>>(&contents)
            .unwrap()
            .into_iter()
            .map(|entry| (entry["file"].as_str().unwrap().to_owned(), entry))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    p.ok(&["build", "--release", "--binaries", "--tests"]);
    let before = entries();
    assert_eq!(before.len(), 4);

    p.remove(deleted);
    p.ok(&["build", "--libs"]);
    let after = entries();
    assert_eq!(after.len(), 3);
    assert_eq!(after[program], before[program]);
    assert_eq!(after[test], before[test]);
    assert_ne!(after[library], before[library]);
    assert!(
        after[library]["output"]
            .as_str()
            .unwrap()
            .starts_with("build/debug/")
    );
    assert!(!after.contains_key(deleted));

    p.ok(&["build", "--libs"]);
    p.remove(test);
    p.ok(&["build", "--libs"]);
    assert_eq!(entries().len(), 2);
    assert!(!entries().contains_key(test));

    // Unselected sources must not retain flags from a different environment.
    p.write("easypp.conf", "[environment.lab]\n");
    p.ok(&["build", "--environment", "lab", "--libs"]);
    assert!(!entries().contains_key(program));
    p.ok(&["build", "--environment", "lab", "--binaries"]);
    assert!(entries().contains_key(program));
    p.ok(&["build", "--environment", "local", "--libs"]);
    assert!(!entries().contains_key(program));
}

#[test]
fn unavailable_programs_are_not_suggested_after_exclusion() {
    let p = Project::temporary("excluded-program");
    p.write("src/bin/hidden.c", "int main(void) { return 0; }\n")
        .write("src/bin/visible/main.c", "int main(void) { return 0; }\n")
        .write("easypp.conf", "exclude = ['src/bin/hidden.c']\n");
    let message = p.fails(&["run", "missing"]);
    assert!(message.contains("Available: visible"), "{message}");
    assert!(!message.contains("hidden"), "{message}");
}

#[test]
fn named_run_and_debug_skip_unrelated_executable_discovery() {
    let p = Project::temporary("named-executable");
    p.write("src/bin/main.c", "int main(void) { return 0; }\n");
    p.write("src/bin/unrelated.c", "int main(void) { return 0; }\n");
    p.write("src/tests/check.c", "int main(void) { return 0; }\n");
    p.ok(&["build", "--release", "--binaries", "--tests"]);
    p.write("src/bin/unrelated.cpp", "int main() { # }\n");
    p.ok(&["run", "main", "--release"]);
    assert!(p.exists("build/release/bin/unrelated"));
    let database = fs::read_to_string(p.dir.join("compile_commands.json")).unwrap();
    assert!(database.contains("src/bin/unrelated.c"));
    assert!(database.contains("src/tests/check.c"));

    assert!(debug_target(&p, "check").contains("build/release/tests/check"));
}

#[test]
fn debug_prefers_a_generated_program_to_a_test_with_the_same_name() {
    if !have("python3") {
        return;
    }
    let p = Project::temporary("debug-generated");
    p.write("src/bin/demo/.keep", "")
        .write("src/tests/demo/.keep", "")
        .write(
            "easypp/generate.py",
            r#"import json, sys
from pathlib import Path
if sys.argv[1] == "plan":
    with open("plans", "a") as log:
        log.write("plan\n")
    print(json.dumps([dict(name=k, component=f"src/{k}/demo", outputs=["main.c"])
                      for k in ("bin", "tests")]))
else:
    expected = "tests" if Path("easypp.conf").exists() else "bin"
    assert sys.argv[2] == expected, "ran the wrong generator"
    (Path(sys.argv[3]) / "main.c").write_text("int main(void) { return 0; }\n")
"#,
        );
    assert!(debug_target(&p, "demo").contains("build/release/bin/demo"));
    assert_eq!(fs::read_to_string(p.dir.join("plans")).unwrap(), "plan\n");

    p.write("easypp.conf", r#"exclude = ["src/bin/demo"]"#);
    assert!(debug_target(&p, "demo").contains("build/release/tests/demo"));
}

fn debug_target(p: &Project, name: &str) -> String {
    use std::os::unix::fs::PermissionsExt;

    p.write("tools/lldb", "#!/bin/sh\nprintf '%s\\n' \"$@\"\n");
    fs::set_permissions(p.dir.join("tools/lldb"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = Command::new(easypp())
        .args(["debug", name, "--release"])
        .current_dir(&p.dir)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output));
    text(&output)
}

#[test]
fn run_reports_a_program_killed_by_a_signal() {
    let p = Project::temporary("killed-program");
    p.write(
        "src/bin/crash.c",
        "#include <stdlib.h>\nint main(void) { abort(); }\n",
    )
    .write("src/bin/seven.c", "int main(void) { return 7; }\n");
    let out = p.run(&["run", "crash", "--release"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("error: crash was stopped by signal: 6"),
        "{}",
        text(&out)
    );
    let out = p.run(&["run", "seven", "--release"]);
    assert_eq!(out.status.code(), Some(7), "{}", text(&out));
    assert!(!text(&out).contains("signal"), "{}", text(&out));
}

#[test]
fn libraries_link_after_a_byte_order_mark_or_stray_quote() {
    let p = Project::temporary("source-scanning");
    p.write("src/libs/score/score.h", "int score(void);\n")
        .write(
            "src/libs/score/score.c",
            "#include \"score.h\"\nint score(void) { return 0; }\n",
        )
        .write(
            "src/bin/marked.c",
            "\u{feff}#include \"score/score.h\"\nint main(void) { return score(); }\n",
        )
        .write(
            "src/bin/quoted.c",
            "/* License */\n#ifdef _WIN32\n#error You can't build this on Windows\n#endif\n\
             #include \"score/score.h\"\nint main(void) { return score(); }\n",
        );
    p.ok(&["run", "marked"]);
    p.ok(&["run", "quoted"]);
}

#[test]
fn uppercase_extensions_build_as_cpp() {
    let p = Project::temporary("uppercase-extensions");
    p.write(
        "src/libs/score/score.hpp",
        "namespace score { int value(); }\n",
    )
    .write(
        "src/libs/score/score.CPP",
        "#include \"score.hpp\"\nint score::value() { return 0; }\n",
    );
    let program = "#include \"score/score.hpp\"\nint main() { return score::value(); }\n";
    for file in [
        "bin/a.C",
        "bin/b.CC",
        "bin/c.CXX",
        "bin/d.C++",
        "tests/t.CC",
    ] {
        p.write(&format!("src/{file}"), program);
    }
    // GCC takes some of these names for linker input unless told the language.
    for (cc, cxx) in [("clang", "clang++"), ("gcc", "g++")] {
        let out = Command::new(easypp())
            .args(["test", "--release"])
            .current_dir(&p.dir)
            .env("CC", cc)
            .env("CXX", cxx)
            .output()
            .unwrap();
        assert!(text(&out).contains("1 passed; 0 failed"), "{}", text(&out));
        for name in ["a", "b", "c", "d"] {
            let out = Command::new(easypp())
                .args(["run", name, "--release"])
                .current_dir(&p.dir)
                .env("CC", cc)
                .env("CXX", cxx)
                .output()
                .unwrap();
            assert!(out.status.success(), "{cxx} {name}: {}", text(&out));
        }
    }
    p.ok(&["export-cmake"]);
    if have("cmake") && have("ninja") {
        for args in [
            &[
                "-S",
                ".",
                "-B",
                "out",
                "-G",
                "Ninja",
                "-DCMAKE_CXX_COMPILER=g++",
            ][..],
            &["--build", "out"],
            &["--build", "out", "--target", "test"],
        ] {
            let out = Command::new("cmake")
                .args(args)
                .current_dir(&p.dir)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {}", text(&out));
        }
    }
}

#[test]
fn compile_database_keeps_program_and_test_with_the_same_name() {
    let p = Project::new("shared-name");
    p.remove("src");
    let program = "src/bin/check \"quoted\".cpp";
    let test = "src/tests/check \"quoted\".cpp";
    p.write(program, "int main() {}\n")
        .write(test, "int main() {}\n");

    p.ok(&["test"]);
    p.ok(&["run"]);
    assert!(p.exists("build/debug/tests/check \"quoted\""));

    let database = fs::read_to_string(p.dir.join("compile_commands.json")).unwrap();
    let entries: Vec<serde_json::Value> = serde_json::from_str(&database).unwrap();
    assert_eq!(entries.len(), 2);
    for (entry, source) in entries.iter().zip([program, test]) {
        assert_eq!(entry["file"], source);
        assert!(
            entry["arguments"]
                .as_array()
                .unwrap()
                .iter()
                .any(|argument| argument == source)
        );
    }
}

/// GCC 13, the default on Ubuntu 24.04 and many clusters, only knows C23 as c2x.
#[cfg(unix)]
#[test]
fn c_sources_build_with_a_compiler_that_predates_the_c23_spelling() {
    use std::os::unix::fs::PermissionsExt;
    if !have("gcc") {
        return;
    }
    let p = Project::temporary("older-gcc");
    p.write(
        "bin/older-gcc",
        "#!/bin/sh\nfor arg; do case $arg in -std=c23|-std=gnu23)\n\
         echo \"gcc: error: unrecognized command-line option '$arg'\" >&2; exit 1;;\nesac; done\n\
         exec gcc \"$@\"\n",
    )
    .write(
        "src/thirdparty/twice/twice.h",
        "#pragma once\nint twice(int value);\n",
    )
    .write(
        "src/thirdparty/twice/twice.c",
        "#include \"twice.h\"\nint twice(int value) { return 2 * value; }\n",
    )
    .write(
        "src/bin/app.c",
        "#include <twice/twice.h>\nint main(void) { bool ok = twice(2) == 4; return !ok; }\n",
    );
    let compiler = p.dir.join("bin/older-gcc");
    fs::set_permissions(&compiler, fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(easypp())
        .args(["run", "--release"])
        .env("CC", &compiler)
        .current_dir(&p.dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
}
