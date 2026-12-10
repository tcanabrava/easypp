//! End-to-end tests: each one creates a project in a temporary folder and
//! drives the real `easypp` binary. They need clang (with its sanitizer
//! runtimes); `export_cmake_builds` also needs cmake and ninja.
//!
//! `cargo test` also builds and tests every example.
//! See the CI workflow for the additional dependencies.

#![cfg(not(miri))] // The CLI suite spawns native executables.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Project {
    dir: PathBuf,
}

impl Project {
    fn temporary(test: &str) -> Project {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let parent = std::env::temp_dir().join(format!(
            "easypp-it-{}-{}-{}",
            std::process::id(),
            test,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&parent).unwrap();
        Project {
            dir: parent.join("p"),
        }
    }

    /// `easypp new` in a fresh temporary folder.
    fn new(test: &str) -> Project {
        let project = Self::temporary(test);
        let out = Command::new(easypp())
            .arg("new")
            .arg("p")
            .current_dir(project.dir.parent().unwrap())
            .output()
            .unwrap();
        assert!(out.status.success(), "easypp new failed: {}", text(&out));
        project
    }

    fn copy_example(example: &Path) -> Project {
        let project = Self::temporary(&example.file_name().unwrap().to_string_lossy());
        fs::create_dir(&project.dir).unwrap();
        let mut copy = Command::new("cp");
        copy.arg("-a");
        for entry in fs::read_dir(example).unwrap() {
            let entry = entry.unwrap();
            if !matches!(
                entry.file_name().to_str(),
                Some("build" | "compile_commands.json" | "build-cmake")
            ) {
                copy.arg(entry.path());
            }
        }
        let out = copy.arg(&project.dir).output().unwrap();
        assert!(
            out.status.success(),
            "copy {}: {}",
            example.display(),
            text(&out)
        );
        project
    }

    fn write(&self, path: &str, content: &str) -> &Self {
        let path = self.dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
        self
    }

    fn remove(&self, path: &str) {
        let path = self.dir.join(path);
        if path.is_dir() {
            fs::remove_dir_all(path).unwrap();
        } else {
            fs::remove_file(path).unwrap();
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(easypp())
            .args(args)
            .current_dir(&self.dir)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "easypp {args:?} failed:\n{}",
            text(&out)
        );
        text(&out)
    }

    fn fails(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(
            !out.status.success(),
            "easypp {args:?} should have failed:\n{}",
            text(&out)
        );
        text(&out)
    }

    fn exists(&self, path: &str) -> bool {
        self.dir.join(path).exists()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.dir.parent().unwrap());
    }
}

fn easypp() -> &'static str {
    env!("CARGO_BIN_EXE_easypp")
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn have(tool: &str) -> bool {
    Command::new(tool)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn have_arm64_qemu() -> bool {
    have("aarch64-linux-gnu-g++")
        && Path::new("/usr/aarch64-linux-gnu").is_dir()
        && (have("qemu-aarch64") || have("qemu-aarch64-static"))
}

#[test]
fn refuses_sudo_before_touching_the_project() {
    let p = Project::temporary("refuse-sudo");
    for (marker, value) in [
        ("SUDO_UID", "1000"),
        ("SUDO_USER", "builder"),
        ("SUDO_COMMAND", "easypp new created"),
    ] {
        let output = Command::new(easypp())
            .args(["new", "created"])
            .current_dir(p.dir.parent().unwrap())
            .env_remove("SUDO_UID")
            .env_remove("SUDO_USER")
            .env_remove("SUDO_COMMAND")
            .env(marker, value)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(text(&output).contains("easypp does not run through sudo"));
        assert!(!p.dir.parent().unwrap().join("created").exists());
    }
}

#[test]
fn arm64_linux_build_run_and_tests_use_qemu() {
    if !have_arm64_qemu() {
        return;
    }
    let p = Project::new("qemu-arm64");
    p.remove("src");
    p.write("src/libs/sum/sum.h", "#pragma once\n#ifdef __cplusplus\nextern \"C\" {\n#endif\nint sum(int left, int right);\n#ifdef __cplusplus\n}\n#endif\n");
    p.write(
        "src/libs/sum/sum.c",
        "#include \"sum.h\"\nint sum(int left, int right) { return left + right; }\n",
    );
    p.write(
        "src/bin/check.cpp",
        r#"
#include "sum/sum.h"
#include <iostream>
#include <string_view>
int main(int argc, char** argv) {
    if (argc != 2 || std::string_view(argv[1]) != "passed through") return 1;
#ifdef __aarch64__
    std::cout << "ARM64 " << sum(19, 23) << '\n';
#else
    std::cout << "host " << sum(19, 23) << '\n';
#endif
}
"#,
    );
    p.write("src/tests/target_test.cpp", "#include \"sum/sum.h\"\nint main() {\n#ifdef __aarch64__\nreturn sum(19, 23) != 42;\n#else\nreturn 1;\n#endif\n}\n");
    assert!(
        p.ok(&["doctor", "--target", "aarch64-linux-gnu"])
            .contains("qemu-aarch64")
    );
    assert!(!p.exists("build"));
    assert!(
        p.ok(&[
            "run",
            "--target",
            "aarch64-linux-gnu",
            "--",
            "passed through"
        ])
        .contains("ARM64 42")
    );
    let built = p.ok(&["build", "--target", "aarch64-linux-gnu", "--test"]);
    assert!(built.contains("Compiling"), "{built}");
    assert!(!built.contains("running 1 test"), "{built}");
    assert!(
        p.ok(&["test", "--target", "aarch64-linux-gnu"])
            .contains("1 passed")
    );
    assert!(
        !p.ok(&["build", "--target", "aarch64-linux-gnu"])
            .contains("Compiling")
    );
    let native = if std::env::consts::ARCH == "aarch64" {
        "ARM64 42"
    } else {
        "host 42"
    };
    assert!(p.ok(&["run", "--", "passed through"]).contains(native));
    assert!(
        p.ok(&[
            "run",
            "--target",
            "aarch64-linux-gnu",
            "--",
            "passed through"
        ])
        .contains("ARM64 42")
    );
    p.ok(&["clean", "--target", "aarch64-linux-gnu"]);
    assert!(p.exists("build/debug/bin/check"));
}

#[test]
fn qemu_cpp_example_runs_and_passes_its_test_on_arm64() {
    if !have_arm64_qemu() {
        return;
    }
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/qemu-cpp");
    let project = Project::copy_example(&example);
    assert!(
        project
            .ok(&["run", "--target", "aarch64-linux-gnu"])
            .contains("ARM64 checksum: 42")
    );
    assert!(
        project
            .ok(&["test", "--target", "aarch64-linux-gnu"])
            .contains("1 passed")
    );
    assert!(
        project
            .ok(&[
                "run",
                "--target",
                "aarch64-linux-gnu",
                "--linkage",
                "shared"
            ])
            .contains("ARM64 checksum: 42")
    );
    assert!(
        project
            .ok(&[
                "test",
                "--target",
                "aarch64-linux-gnu",
                "--linkage",
                "shared"
            ])
            .contains("1 passed")
    );
}

#[test]
fn doctor_checks_the_toolchain_inside_and_outside_projects() {
    let standalone = Project::temporary("doctor-standalone");
    fs::create_dir(&standalone.dir).unwrap();
    assert!(standalone.ok(&["doctor"]).contains("local toolchain"));
    assert!(!standalone.exists("build"));

    let project = Project::new("doctor");
    let report = project.ok(&["doctor"]);
    assert!(
        report.contains("C++23 standard library and linker"),
        "{report}"
    );
    assert!(report.contains("1 executable(s)"), "{report}");
    assert!(!project.exists("build") && !project.exists("compile_commands.json"));
}

#[test]
fn doctor_explains_installed_header_providers_and_alternatives() {
    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("doctor-explain");
    p.write(
        "src/bin/main.cpp",
        "#include \"bridge.hpp\"\n#include <auditfixture.h>\n#include <missing_doctor_fixture_xyz.h>\nint main() {}\n",
    );
    p.write("src/bin/bridge.hpp", "#include <auditfixture.h>\n");
    for version in [1, 2] {
        p.write(&format!("include/audit-{version}.0/auditfixture.h"), "");
        p.write(&format!("pc/audit{version}.pc"), &format!(
            "Name: audit{version}\nDescription: Doctor fixture\nVersion: {version}.0\nCflags: -I${{pcfiledir}}/../include/audit-{version}.0\n"
        ));
    }
    let output = Command::new(easypp())
        .args(["doctor", "--explain"])
        .current_dir(&p.dir)
        .env("PKG_CONFIG_PATH", p.dir.join("pc"))
        .env("LOADEDMODULES", "compiler/1:math/2")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output));
    let diagnostics = text(&output);
    for expected in [
        "#include <auditfixture.h>",
        "Used by src/bin/bridge.hpp",
        "Used by src/bin/main.cpp",
        "package header match ranked by include path specificity and version",
        "Provider audit2",
        "Version 2.0",
        "/pc/audit2.pc",
        "Other installed packages with this header",
        "#include <missing_doctor_fixture_xyz.h>",
        "no compiler header or eligible package supplied this include",
        "compiler/1, math/2",
    ] {
        assert!(diagnostics.contains(expected), "{diagnostics}");
    }
    let audit = diagnostics
        .split_once("#include <auditfixture.h>")
        .unwrap()
        .1
        .split_once("#include <missing_doctor_fixture_xyz.h>")
        .unwrap()
        .0;
    assert!(audit.contains("Used by src/bin/bridge.hpp"));
    assert!(audit.contains("Used by src/bin/main.cpp"));
    assert!(audit.lines().any(|line| line.contains("Provider header")
        && line.ends_with("/include/audit-2.0/auditfixture.h")));
    assert!(
        audit.lines().any(|line| line.contains("audit1 at")
            && line.ends_with("/include/audit-1.0/auditfixture.h"))
    );
    assert_eq!(diagnostics.matches("#include <auditfixture.h>").count(), 1);
    assert!(!p.exists("build"));
}

#[test]
fn doctor_reports_missing_cuda_and_conan_without_installing_or_building() {
    let project = Project::new("doctor-missing");
    project.write("src/bin/kernel.cu", "int main() { return 0; }\n");
    project.write("conanfile.txt", "[requires]\nzlib/1.3.1\n");
    let tools = project.dir.join("empty-path");
    fs::create_dir(&tools).unwrap();
    let out = Command::new(easypp())
        .arg("doctor")
        .current_dir(&project.dir)
        .env("PATH", tools)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let report = text(&out);
    for diagnostic in [
        "Cannot run clang",
        "Conan 2 is missing",
        "CUDA sources require nvcc",
    ] {
        assert!(report.contains(diagnostic), "{report}");
    }
    assert!(!project.exists("build") && !project.exists("compile_commands.json"));
}

#[test]
fn help_exposes_nested_commands_and_command_specific_options() {
    let p = Project::new("help");
    assert!(p.ok(&[]).contains("easypp help deps add"));
    let dependencies = p.ok(&["deps", "--help"]);
    assert!(dependencies.contains("add") && dependencies.contains("install"));
    let add = p.ok(&["help", "deps", "add"]);
    assert!(add.contains("<NAME/VERSION>") && add.contains("--build-missing"));
    assert!(p.ok(&["test", "--help"]).contains("--timeout"));
    assert!(!p.ok(&["run", "--help"]).contains("--timeout"));
    assert!(p.fails(&["build", "-j0"]).contains("0"));
}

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
    p.ok(&["build", "--release", "--test", "--report"]);
    assert!(p.exists("build/release/tests/check"));
    assert!(!p.exists("build/release/bin/check"));
    let report = "build/release/build-report.json";
    assert!(!p.exists("test-ran"));
    p.ok(&["build", "--release", "--test", "--frozen", report]);
    assert!(!p.exists("test-ran"));
    p.ok(&["build", "--release", "--binaries", "--test", "--report"]);
    assert!(p.exists("build/release/bin/check"));
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(p.dir.join(report)).unwrap()).unwrap();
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
        p.fails(&["build", "--release", "--test"])
            .contains("would both produce an executable named 'check'")
    );

    p.remove("src/tests/check.c");
    p.write("src/bin/check.c", "int main(void) { return 0; }\n");
    p.ok(&["build", "--release", "--test"]);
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
    p.ok(&["build", "--release", "--binaries", "--test"]);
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
    p.ok(&["build", "--release", "--binaries", "--test"]);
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
}

#[test]
fn named_run_and_debug_skip_unrelated_executable_discovery() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::temporary("named-executable");
    p.write("src/bin/main.c", "int main(void) { return 0; }\n");
    p.write("src/bin/unrelated.c", "int main(void) { return 0; }\n");
    p.write("src/tests/check.c", "int main(void) { return 0; }\n");
    p.ok(&["build", "--release", "--binaries", "--test"]);
    p.write("src/bin/unrelated.cpp", "int main() { # }\n");
    p.ok(&["run", "main", "--release"]);
    assert!(p.exists("build/release/bin/unrelated"));
    let database = fs::read_to_string(p.dir.join("compile_commands.json")).unwrap();
    assert!(database.contains("src/bin/unrelated.c"));
    assert!(database.contains("src/tests/check.c"));

    p.write("tools/lldb", "#!/bin/sh\nprintf '%s\\n' \"$@\"\n");
    fs::set_permissions(p.dir.join("tools/lldb"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = Command::new(easypp())
        .args(["debug", "check", "--release"])
        .current_dir(&p.dir)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("build/release/tests/check"));
}

#[test]
fn new_project_builds_runs_and_tests() {
    let p = Project::new("new");
    assert!(p.ok(&["run"]).contains("Hello, world!"));
    assert!(p.ok(&["test"]).contains("1 passed; 0 failed"));
    assert!(p.exists("compile_commands.json"));
    assert!(p.exists(".clang-format") && p.exists(".clang-tidy"));
    assert!(p.ok(&["--version"]).starts_with("easypp "));
}

#[test]
fn beginner_assignment_walkthrough() {
    let p = Project::temporary("beginner");
    p.write(
        "src/bin/main.cpp",
        "#include <iostream>\nint main() { std::cout << 42 << '\\n'; }\n",
    );
    assert!(p.ok(&["run"]).contains("42"));

    p.write(
        "src/libs/score/score.hpp",
        "#pragma once\nint score(int points);\n",
    );
    p.write(
        "src/bin/main.cpp",
        "#include <iostream>\n#include \"score.hpp\"\nint main() { std::cout << score(21) << '\\n'; }\n",
    );
    let missing = p.fails(&["run"]);
    assert!(missing.contains("fatal error"), "{missing}");
    assert!(missing.contains("include it with its folder"), "{missing}");

    p.write(
        "src/bin/main.cpp",
        "#include <iostream>\n#include \"score/score.hpp\"\nint main() { std::cout << score(21) << '\\n'; }\n",
    );
    let undefined = p.fails(&["run"]);
    assert!(
        undefined.contains("src/libs/score/score.hpp but no .cpp file defines it"),
        "{undefined}"
    );
    assert!(
        undefined.contains("Project libraries selected for this target: score."),
        "{undefined}"
    );
    assert!(undefined.contains("--verbose"), "{undefined}");

    p.write(
        "src/libs/score/score.cpp",
        "#include \"score.hpp\"\nint score(int points) { return points * 2; }\n",
    );
    p.write(
        "src/tests/score_test.cpp",
        "#include \"score/score.hpp\"\nint main() { return score(21) == 42 ? 0 : 1; }\n",
    );
    assert!(p.ok(&["run"]).contains("42"));
    assert!(p.ok(&["test"]).contains("1 passed; 0 failed"));
}

#[test]
fn build_report_records_the_selected_package_and_compiler() {
    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("build-report");
    p.write(
        "src/bin/main.cpp",
        "#include <reportfixture.h>\nint main() { return VALUE != 42; }\n",
    );
    p.write("fixture/include/reportfixture.h", "#define VALUE 42\n");
    p.write(
        "fixture/pkgconfig/reportfixture.pc",
        "Name: reportfixture\nDescription: build report fixture\nVersion: 1.2.3\nCflags: -I${pcfiledir}/../include\n",
    );
    let build = |args: &[&str]| {
        let output = Command::new(easypp())
            .args(args)
            .current_dir(&p.dir)
            .env("PKG_CONFIG_PATH", p.dir.join("fixture/pkgconfig"))
            .env_remove("LMOD_CMD")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
    };
    let report_path = "build/release/build-report.json";
    build(&["build", "--release"]);
    assert!(!p.exists(report_path));
    build(&["build", "--release", "--report"]);
    let first = fs::read_to_string(p.dir.join(report_path)).unwrap();
    let report: serde_json::Value = serde_json::from_str(&first).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["profile"], "release");
    assert_eq!(report["programs"][0]["name"], "main");
    assert_eq!(report["programs"][0]["dependencies"][0], "reportfixture");
    let package = &report["dependencies"][0];
    assert_eq!(package["provider"], "pkg-config");
    assert_eq!(package["version"], "1.2.3");
    assert!(
        package["metadata"]
            .as_str()
            .unwrap()
            .ends_with("/fixture/pkgconfig/reportfixture.pc")
    );
    assert!(
        report["compilers"]["cpp"]["version"]
            .as_str()
            .is_some_and(|version| !version.is_empty())
    );
    build(&["build", "--release", "--report"]);
    assert_eq!(fs::read_to_string(p.dir.join(report_path)).unwrap(), first);
}

#[test]
fn frozen_build_checks_a_relocated_report_before_compiling() {
    if !have("pkg-config") {
        return;
    }
    let original = Project::temporary("frozen-original");
    let moved = Project::temporary("frozen-moved");
    let source = "src/bin/main.cpp";
    let pc = "fixture/pkgconfig/frozenfixture.pc";
    let package = |version| {
        format!(
            "Name: frozenfixture\nDescription: frozen fixture\nVersion: {version}\nCflags: -I${{pcfiledir}}/../include\n"
        )
    };
    for project in [&original, &moved] {
        project.write(
            source,
            "#include <frozenfixture.h>\nint main() { return VALUE != 42; }\n",
        );
        project.write("fixture/include/frozenfixture.h", "#define VALUE 42\n");
        project.write(pc, &package("1.2.3"));
    }
    let command = |project: &Project| {
        let mut command = Command::new(easypp());
        command
            .args(["build", "--release"])
            .current_dir(&project.dir)
            .env("PKG_CONFIG_PATH", project.dir.join("fixture/pkgconfig"))
            .env_remove("LMOD_CMD")
            .env_remove("LOADEDMODULES");
        command
    };
    let output = command(&original).arg("--report").output().unwrap();
    assert!(output.status.success(), "{}", text(&output));
    fs::copy(
        original.dir.join("build/release/build-report.json"),
        moved.dir.join("expected.json"),
    )
    .unwrap();
    moved.write("hpc.conf", "[lmod]\nmodules = [\"../invalid-module\"]\n");
    let frozen = || {
        command(&moved)
            .current_dir(moved.dir.join("src/bin"))
            .env("LMOD_CMD", "/missing-lmod")
            .args(["--frozen", "../../expected.json"])
            .output()
            .unwrap()
    };
    let output = frozen();
    assert!(output.status.success(), "{}", text(&output));
    assert_eq!(
        fs::read_to_string(moved.dir.join("hpc.conf")).unwrap(),
        "[lmod]\nmodules = [\"../invalid-module\"]\n"
    );

    moved.write(source, "#include <frozenfixture.h>\nint main() { # }\n");
    moved.write(pc, &package("1.2.4"));
    let output = frozen();
    let diagnostics = text(&output);
    assert!(!output.status.success(), "{diagnostics}");
    assert!(
        diagnostics.contains("dependencies[0].version differs"),
        "{diagnostics}"
    );
    assert!(!diagnostics.contains("Compiling"), "{diagnostics}");

    moved.write("conanfile.txt", "[requires]\nzlib/1.3.1\n");
    let output = frozen();
    let diagnostics = text(&output);
    assert!(!output.status.success(), "{diagnostics}");
    assert!(
        diagnostics.contains("frozen build: Conan metadata is missing"),
        "{diagnostics}"
    );
    assert!(
        !diagnostics.contains("Installing Conan dependencies"),
        "{diagnostics}"
    );
}

#[test]
fn frozen_tests_check_the_test_build_before_execution() {
    let p = Project::temporary("frozen-tests");
    p.write("src/bin/check.cpp", "int main() { return 0; }\n");
    p.write(
        "src/tests/check.cpp",
        "#include <cstdio>\nint main() { auto *file = std::fopen(\"test-ran\", \"w\"); return file ? std::fclose(file) : 1; }\n",
    );
    p.write("src/tests/other.cpp", "int main() { return 0; }\n");
    p.write("src/tests/fixture.txt", "expected input\n");
    let program_report = "build/release/build-report.json";
    let test_report = "build/release/test-build-report.json";
    p.ok(&["build", "--release", "--report"]);
    assert!(!p.exists(test_report));
    p.ok(&["test", "check", "--release", "--report"]);
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(p.dir.join(test_report)).unwrap()).unwrap();
    assert_eq!(report["tests"].as_array().unwrap().len(), 1);
    assert_eq!(report["tests"][0]["name"], "check");
    assert_eq!(
        report["test_files"]["src/tests/fixture.txt"]
            .as_str()
            .unwrap()
            .len(),
        64
    );
    assert!(p.exists("test-ran"));
    p.remove("test-ran");

    for (filter, reference, diagnostic) in [
        ("check", program_report, "report is missing test_files"),
        ("other", test_report, "tests[0].name differs"),
        ("missing", test_report, "no tests found matching 'missing'"),
    ] {
        let output = p.run(&["test", filter, "--release", "--frozen", reference]);
        let diagnostics = text(&output);
        assert!(!output.status.success(), "{diagnostics}");
        assert!(diagnostics.contains(diagnostic), "{diagnostics}");
        assert!(!diagnostics.contains("Compiling"), "{diagnostics}");
        assert!(!p.exists("test-ran"));
    }

    p.write("src/tests/fixture.txt", "changed input\n");
    let diagnostics = p.fails(&["test", "check", "--release", "--frozen", test_report]);
    assert!(
        diagnostics.contains("test_files.src/tests/fixture.txt differs"),
        "{diagnostics}"
    );
    assert!(!diagnostics.contains("Compiling"), "{diagnostics}");
    assert!(!p.exists("test-ran"));
    p.write("src/tests/fixture.txt", "expected input\n");

    let output = p.ok(&["test", "check", "--release", "--frozen", test_report]);
    assert!(output.contains("1 passed; 0 failed"), "{output}");
    assert!(p.exists("test-ran"));
}

#[test]
fn frozen_tests_require_the_recorded_arguments_and_timeout() {
    let p = Project::temporary("frozen-test-invocation");
    p.write(
        "src/tests/check.cpp",
        "#include <cstdio>\n#include <cstring>\nint main(int argc, char **argv) { if (argc != 2 || std::strcmp(argv[1], \"expected value\")) return 1; auto *file = std::fopen(\"test-ran\", \"w\"); return file ? std::fclose(file) : 1; }\n",
    );
    p.ok(&[
        "test",
        "--release",
        "--report",
        "--timeout",
        "4",
        "--",
        "expected value",
    ]);
    assert!(p.exists("test-ran"));
    p.remove("test-ran");
    let reference = "build/release/test-build-report.json";
    for (timeout, argument, field) in [
        ("5", "expected value", "test_invocation.timeout_seconds"),
        ("4", "different value", "test_invocation.arguments[0]"),
    ] {
        let output = p.fails(&[
            "test",
            "--release",
            "--frozen",
            reference,
            "--timeout",
            timeout,
            "--",
            argument,
        ]);
        assert!(output.contains(&format!("{field} differs")), "{output}");
        assert!(!output.contains("Compiling"), "{output}");
        assert!(!p.exists("test-ran"));
    }

    p.ok(&[
        "test",
        "--release",
        "--frozen",
        reference,
        "--timeout",
        "4",
        "--",
        "expected value",
    ]);
    assert!(p.exists("test-ran"));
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

#[test]
fn links_a_chain_of_libraries_in_order() {
    let p = Project::new("chain");
    p.write("src/libs/c/c.hpp", "#pragma once\nint c();\n")
        .write("src/libs/c/c.cpp", "#include \"c.hpp\"\nint c() { return 1; }\n")
        .write("src/libs/b/b.hpp", "#pragma once\nint b();\n")
        .write("src/libs/b/b.cpp", "#include \"b.hpp\"\n#include \"c/c.hpp\"\nint b() { return c() + 1; }\n")
        .write("src/libs/a/a.hpp", "#pragma once\nint a();\n")
        .write("src/libs/a/a.cpp", "#include \"a.hpp\"\n#include \"b/b.hpp\"\nint a() { return b() + 1; }\n")
        .write(
            "src/bin/abc.cpp",
            "#include \"a/a.hpp\"\n#include <cstdio>\nint main() { std::printf(\"%d\\n\", a()); }\n",
        );
    assert!(p.ok(&["info"]).contains("links: a, b, c"));
    assert!(p.ok(&["run", "abc"]).contains('3'));
    p.ok(&["build", "--linkage", "shared"]);
    assert!(p.ok(&["run", "abc", "--linkage", "shared"]).contains('3'));
    for name in ["a", "b", "c"] {
        assert!(p.exists(&format!("build/debug/lib/lib{name}.a")));
        assert!(p.exists(&format!("build/shared/debug/lib/lib{name}.so")));
    }
    assert!(p.ok(&["test", "--linkage", "shared"]).contains("1 passed"));
    let incremental = p.ok(&["build", "--linkage", "shared"]);
    assert!(!incremental.contains("Compiling") && !incremental.contains("Linking"));
    p.ok(&["clean", "--linkage", "shared"]);
    assert!(!p.exists("build/shared"));
    assert!(p.exists("build/debug/lib/liba.a"));
}

#[test]
fn library_headers_need_their_folder() {
    let p = Project::new("include");
    p.write(
        "src/bin/hello.cpp",
        "#include \"greeting.hpp\"\nint main() { return 0; }\n",
    );
    let out = p.fails(&["build"]);
    assert!(
        out.contains("write #include \"greeting/greeting.hpp\""),
        "{out}"
    );
}

#[test]
fn library_cycles_are_errors() {
    let p = Project::new("cycle");
    p.write("src/libs/x/x.hpp", "#pragma once\n#include \"y/y.hpp\"\n")
        .write("src/libs/y/y.hpp", "#pragma once\n#include \"x/x.hpp\"\n");
    assert!(
        p.fails(&["build"])
            .contains("circular dependency between libraries")
    );
}

#[test]
fn skips_includes_for_other_platforms() {
    let p = Project::new("cond");
    p.write(
        "src/bin/hello.cpp",
        "#ifdef _WIN32\n#include <windows.h>\n#include \"nope/nope.hpp\"\n#endif\nint main() { return 0; }\n",
    );
    p.ok(&["build"]);
}

#[test]
fn removes_stale_outputs() {
    let p = Project::new("stale");
    p.write("src/bin/other.cpp", "int main() { return 0; }\n");
    p.ok(&["build"]);
    assert!(p.exists("build/debug/bin/other"));
    p.remove("src/bin/other.cpp");
    assert!(p.ok(&["build"]).contains("Removed"));
    assert!(!p.exists("build/debug/bin/other"));
    assert!(p.exists("build/debug/bin/hello"));
}

#[test]
fn executable_names_cannot_collide_with_command_stamps() {
    let p = Project::new("executable-stamp");
    p.remove("src");
    p.write(
        "src/bin/hello.c",
        "#include <stdio.h>\nint main(void) { puts(\"one\"); }\n",
    )
    .write(
        "src/bin/hello.cmd.c",
        "#include <stdio.h>\nint main(void) { puts(\"two\"); }\n",
    )
    .write("src/bin/hello.d.c", "int main(void) { return 0; }\n");
    p.ok(&["build"]);
    assert!(p.ok(&["run", "hello"]).contains("one\n"));
    assert!(p.ok(&["run", "hello.cmd"]).contains("two\n"));
    p.remove("src/bin/hello.cmd.c");
    p.remove("src/bin/hello.d.c");
    let output = p.ok(&["build"]);
    assert!(!output.contains("Linking"), "{output}");
    assert!(!p.exists("build/debug/bin/hello.cmd") && !p.exists("build/debug/bin/hello.d"));
}

#[test]
fn slurm_runs_create_and_reuse_a_launcher() {
    use std::os::unix::fs::PermissionsExt;

    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("slurm-launcher");
    p.write(
        "src/bin/probe.c",
        "/*\n#include <mpi.h>\n*/\n#include <string.h>\nint main(int argc, char **argv) { return argc != 2 || strcmp(argv[1], \"two words\"); }\n",
    );
    p.write(
        "src/bin/parallel.c",
        "#include \"parallel/parallel.h\"\nint main(void) { return run_parallel(); }\n",
    );
    p.write("src/libs/parallel/parallel.h", "int run_parallel(void);\n");
    p.write(
        "src/libs/parallel/parallel.c",
        r#"#include <mpi.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int run_parallel(void) {
    const char *rank = getenv("SLURM_PROCID");
    const char *value = getenv("MPI_FIXTURE");
    if (!rank || !value || strcmp(value, "line one\nline two=2")
        || getenv("MPI_REMOVED") || getenv("EASYPP_SLURM_PLAN")) return 1;
    puts(rank);
    return 0;
}
"#,
    );
    p.write("mpi/include/mpi.h", "/* synthetic MPI header */\n");
    p.write(
        "mpi/pkgconfig/ompi-c.pc",
        &format!(
            "Name: MPI fixture\nDescription: MPI fixture\nVersion: 1\nCflags: -I{}/mpi/include\n",
            p.dir.display(),
        ),
    );
    p.write(
        "tools/lmod",
        r#"#!/bin/sh
set -eu
case "$2 $3" in
    '-t avail')
        printf 'mpi/OpenMPI/1\n' >&2
        if [ "${EASYPP_SLURM_PHASE-}" = prepare ]; then
            printf 'mpi/MPICH/1\n' >&2
        fi
        ;;
    'load mpi/MPICH/1')
        echo 'export LOADEDMODULES=mpi/MPICH/1'
        echo 'export PKG_CONFIG_PATH="$PWD/mpi/pkgconfig"'
        ;;
    'load mpi/OpenMPI/1')
        test "$EASYBUILD_PREFIX" = "$PWD/requested-prefix"
        echo 'export LOADEDMODULES=mpi/OpenMPI/1'
        printf '%s\n' "export MPI_FIXTURE=\$'line one\\nline two=2'" 'unset MPI_REMOVED'
        echo 'export PKG_CONFIG_PATH="$PWD/mpi/pkgconfig"'
        ;;
    *) exit 1 ;;
esac
"#,
    );
    p.write(
        "tools/srun",
        r#"#!/bin/sh
set -eu
log="$EASYPP_SLURM_PHASE-options"
printf 'step\n' >> "$log"
tasks=1
while [ "${1#--}" != "$1" ]; do
    printf '%s\n' "$1" >> "$log"
    case "$1" in --ntasks=*) tasks=${1#*=} ;; esac
    shift
done
if [ "$EASYPP_SLURM_PHASE" = prepare ]; then
    test "$tasks" -eq 1
    if [ -f slow-prepare ]; then
        sleep 11
    fi
    SLURM_STEP_ID=0 SLURM_NTASKS=1 EASYBUILD_PREFIX="$PWD/site-prefix" exec "$@"
fi
printf '%s\n' "$OMP_NUM_THREADS" >> openmp-threads
rank=0
while [ "$rank" -lt "$tasks" ]; do
    SLURM_STEP_ID=1 SLURM_PROCID=$rank CC=/missing-compiler "$@"
    rank=$((rank+1))
done
"#,
    );
    p.write(
        "tools/salloc",
        r#"#!/bin/sh
set -eu
while [ "${1#--}" != "$1" ]; do
    printf '%s\n' "$1" >> salloc-options
    case "$1" in
        --ntasks=*) export SLURM_NTASKS=${1#*=} ;;
        --cpus-per-task=*) export SLURM_CPUS_PER_TASK=${1#*=} ;;
    esac
    shift
done
SLURM_JOB_ID=456 exec "$@"
"#,
    );
    for tool in ["lmod", "salloc", "srun"] {
        fs::set_permissions(
            p.dir.join("tools").join(tool),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let run = |active_allocation: bool, args: &[&str]| {
        let mut command = Command::new(easypp());
        command
            .args(args)
            .current_dir(&p.dir)
            .env("PATH", &path)
            .env("LMOD_CMD", p.dir.join("tools/lmod"))
            .env("MPI_REMOVED", "remove me")
            .env("EASYBUILD_PREFIX", p.dir.join("requested-prefix"))
            .env("PKG_CONFIG_LIBDIR", p.dir.join("no-system-mpi"))
            .env_remove("PKG_CONFIG_PATH")
            .env_remove("LOADEDMODULES")
            .env_remove("SLURM_JOB_ID")
            .env_remove("SLURM_STEP_ID")
            .env_remove("SLURM_MPI_TYPE")
            .env_remove("PMIX_RANK")
            .env_remove("PMI_RANK")
            .env_remove("OMP_NUM_THREADS")
            .env_remove("EASYPP_SLURM_LAUNCHED");
        if active_allocation {
            command
                .env("SLURM_JOB_ID", "123")
                .env("SLURM_NTASKS", "4")
                .env("SLURM_CPUS_PER_TASK", "2");
        }
        command.output().unwrap()
    };

    let serial = ["run", "--release", "probe", "--", "two words"];
    let local = run(false, &serial);
    assert!(local.status.success(), "{}", text(&local));
    assert!(!p.exists("run.slurm"));
    p.remove("hpc.conf");
    p.remove("build");
    let profile = "[slurm]\nnodes = 2\ntasks_per_node = 2\ncpus_per_task = 3\ngpus_per_node = 1\npartition = \"interactive\"\nqos = \"debug\"\nconstraint = \"gpu\"\ntime = \"00:05:00\"\n";
    p.write("hpc.conf", profile);
    p.write("slow-prepare", "");
    let first = run(true, &serial);
    p.remove("slow-prepare");
    assert!(first.status.success(), "{}", text(&first));
    let first = text(&first);
    assert!(
        first.contains("still waiting for the build step in Slurm job"),
        "{first}"
    );
    assert!(first.contains("Wrote run.slurm"), "{first}");
    assert_eq!(first.matches("Compiling src/bin/probe.c").count(), 1);
    assert!(!p.exists("salloc-options"));
    let launcher = fs::read_to_string(p.dir.join("run.slurm")).unwrap();
    let edited = format!("echo edited-launcher >&2\n{launcher}");
    p.write("run.slurm", &edited);
    let second = run(false, &["run", "--release", "parallel"]);
    assert!(second.status.success(), "{}", text(&second));
    assert_eq!(String::from_utf8_lossy(&second.stdout), "0\n1\n2\n3\n");
    let second = text(&second);
    assert!(
        second.contains("Slurm resources from hpc.conf (2 node(s), 4 task(s), 3 CPU(s) per task)"),
        "{second}"
    );
    assert!(second.contains("edited-launcher"), "{second}");
    assert_eq!(second.matches("Compiling src/bin/parallel.c").count(), 1);
    assert_eq!(
        first
            .matches("Compiling src/libs/parallel/parallel.c")
            .count()
            + second
                .matches("Compiling src/libs/parallel/parallel.c")
                .count(),
        1,
        "{first}\n{second}"
    );
    assert_eq!(fs::read_to_string(p.dir.join("run.slurm")).unwrap(), edited);
    assert_eq!(fs::read_to_string(p.dir.join("hpc.conf")).unwrap(), profile);
    assert_eq!(
        fs::read_to_string(p.dir.join("salloc-options")).unwrap(),
        "--nodes=2\n--ntasks=4\n--ntasks-per-node=2\n--cpus-per-task=3\n--gres=gpu:1\n--partition=interactive\n--qos=debug\n--constraint=gpu\n--time=00:05:00\n"
    );
    let build_steps = fs::read_to_string(p.dir.join("prepare-options")).unwrap();
    assert_eq!(build_steps.matches("--ntasks=1\n").count(), 2);
    let launch_steps = fs::read_to_string(p.dir.join("launch-options")).unwrap();
    assert_eq!(
        launch_steps,
        concat!(
            "step\n--kill-on-bad-exit=1\n--cpus-per-task=2\n--nodes=1\n--ntasks=1\n",
            "step\n--kill-on-bad-exit=1\n--cpus-per-task=3\n--ntasks=4\n--mpi=pmix\n",
        )
    );
    assert_eq!(
        fs::read_to_string(p.dir.join("openmp-threads")).unwrap(),
        "2\n3\n"
    );
    p.write("src/bin/probe.c", "#error failed build\n");
    let failure = run(true, &serial);
    assert!(!failure.status.success(), "{}", text(&failure));
    assert!(text(&failure).contains("failed build"));
    assert_eq!(
        fs::read_to_string(p.dir.join("launch-options")).unwrap(),
        launch_steps
    );
    assert!(fs::read_dir(&p.dir).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".easypp-slurm-")
    }));
}

#[test]
fn escaped_depfile_paths_stay_incremental() {
    let p = Project::temporary("escaped-depfile");
    p.write(
        "src/bin/probe.cpp",
        "#include <cstdio>\n#include \"header#$.hpp\"\nint main() { std::printf(\"%d\\n\", VALUE); }\n",
    );
    p.write("src/bin/header#$.hpp", "#define VALUE 13\n");

    let first = p.ok(&["run", "--release"]);
    assert!(first.contains("Compiling src/bin/probe.cpp"), "{first}");
    assert!(first.lines().any(|line| line == "13"), "{first}");
    let warm = p.ok(&["build", "--release"]);
    assert!(!warm.contains("Compiling "), "{warm}");

    p.write("src/bin/header#$.hpp", "#define VALUE 42\n");
    let rebuilt = p.ok(&["run", "--release"]);
    assert!(rebuilt.contains("Compiling src/bin/probe.cpp"), "{rebuilt}");
    assert!(rebuilt.lines().any(|line| line == "42"), "{rebuilt}");
}

#[test]
fn saves_and_replays_hpc_module_choices() {
    use std::os::unix::fs::PermissionsExt;

    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("hpc-config");
    p.write(
        "src/bin/check.cpp",
        "#include <mpi.h>\nint main() { return VALUE != EXPECTED; }\n",
    );
    p.write("first/include/mpi.h", "#define VALUE 1\n");
    p.write("second/include/mpi.h", "#define VALUE 2\n");
    for package in ["first", "second"] {
        let directory = p.dir.join(package);
        p.write(
            &format!("{package}/pkgconfig/ompi-c.pc"),
            &format!(
                "Name: MPI fixture\nDescription: MPI fixture\nVersion: 1\nCflags: -I{}/include\n",
                directory.display()
            ),
        );
    }
    p.write(
        "tools/lmod",
        r#"#!/bin/bash
set -eu
case "$2 $3" in
    '-t avail')
        echo 'mpi/OpenMPI/1' >&2
        ;;
    'load mpi/OpenMPI/1')
        echo 'export LOADEDMODULES=mpi/OpenMPI/1'
        echo 'export PKG_CONFIG_PATH="$PWD/first/pkgconfig"'
        ;;
    'load mpi/OpenMPI/2')
        echo 'export LOADEDMODULES=mpi/OpenMPI/2'
        echo 'export PKG_CONFIG_PATH="$PWD/second/pkgconfig"'
        ;;
    'use '*)
        printf 'export MODULEPATH=%q\n' "$3"
        ;;
    'load mpi/OpenMPI/3')
        test -f "${MODULEPATH-}/provisioned"
        echo 'export LOADEDMODULES=mpi/OpenMPI/3'
        echo 'export PKG_CONFIG_PATH="$PWD/second/pkgconfig"'
        ;;
    *) exit 1 ;;
esac
"#,
    );
    fs::set_permissions(p.dir.join("tools/lmod"), fs::Permissions::from_mode(0o755)).unwrap();
    p.write(
        "tools/eb",
        r#"#!/bin/sh
set -eu
for arg do
    if [ "$arg" = --dry-run ]; then
        echo dry-run >> easybuild-calls
        exit 0
    fi
done
echo install >> easybuild-calls
mkdir -p "$EASYBUILD_PREFIX/modules/all"
touch "$EASYBUILD_PREFIX/modules/all/provisioned"
"#,
    );
    fs::set_permissions(p.dir.join("tools/eb"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let run = |expected| {
        Command::new(easypp())
            .args(["run", "--release"])
            .current_dir(&p.dir)
            .env("LMOD_CMD", p.dir.join("tools/lmod"))
            .env("PATH", &path)
            .env("EASYBUILD_PREFIX", p.dir.join("prefix"))
            .env_remove("LOADEDMODULES")
            .env_remove("MODULEPATH")
            .env_remove("PKG_CONFIG_PATH")
            .env("PKG_CONFIG_LIBDIR", p.dir.join("missing"))
            .env("CPPFLAGS", format!("-DEXPECTED={expected}"))
            .output()
            .unwrap()
    };
    let first = run(1);
    assert!(first.status.success(), "{}", text(&first));
    let generated = fs::read_to_string(p.dir.join("hpc.conf")).unwrap();
    assert!(generated.contains("modules = ["), "{generated}");
    let replayed = run(1);
    assert!(replayed.status.success(), "{}", text(&replayed));

    let edited = "# use a different installation\n[lmod]\nmodules = [\"mpi/OpenMPI/2\"]\n";
    p.write("hpc.conf", edited);
    let replayed = run(2);
    assert!(replayed.status.success(), "{}", text(&replayed));
    assert_eq!(fs::read_to_string(p.dir.join("hpc.conf")).unwrap(), edited);

    p.write(
        "hpc.conf",
        "[lmod]\nmodules = [\"mpi/OpenMPI/3\"]\n\n[easybuild]\nrecipes = [\"OpenMPI-3.eb\"]\n",
    );
    for _ in 0..2 {
        let provisioned = run(2);
        assert!(provisioned.status.success(), "{}", text(&provisioned));
    }
    assert_eq!(
        fs::read_to_string(p.dir.join("easybuild-calls")).unwrap(),
        "dry-run\ninstall\n"
    );

    p.write("hpc.conf", "[lmod]\nmodules = [\"../unsafe\"]\n");
    let invalid = run(2);
    assert!(!invalid.status.success());
    assert!(text(&invalid).contains("hpc.conf: invalid Lmod module name"));
}

#[test]
fn discovers_cuda_from_a_working_nvcc_provider() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let p = Project::temporary("lmod-cuda");
    p.write("src/bin/example.cu", "int main() { return 0; }\n");
    p.write(
        "lmod",
        r#"#!/bin/bash
set -eu
case "$2 $3" in
    '-t avail') printf 'system/CUDA/1\nsystem/CUDA/2\n' >&2 ;;
    'load system/CUDA/1')
        echo 'export LOADEDMODULES=system/CUDA/1'
        echo 'export PATH="$PWD/good/bin:$PATH"'
        ;;
    'load system/CUDA/2')
        echo 'export LOADEDMODULES=system/CUDA/2'
        echo 'export PATH="$PWD/bad/bin:$PATH"'
        ;;
    *) exit 1 ;;
esac
"#,
    );
    p.write("good/bin/nvcc", "#!/bin/sh\ntest \"$1\" = --version\n");
    p.write(
        "bad/bin/nvcc",
        "#!/bin/sh\nprintf 'broken CUDA installation\\n' >&2\nexit 1\n",
    );
    fs::create_dir(p.dir.join("tools")).unwrap();
    symlink("/bin/bash", p.dir.join("tools/bash")).unwrap();
    for path in ["lmod", "good/bin/nvcc", "bad/bin/nvcc"] {
        fs::set_permissions(p.dir.join(path), fs::Permissions::from_mode(0o755)).unwrap();
    }

    let output = Command::new(easypp())
        .args(["build", "--release", "--verbose"])
        .current_dir(&p.dir)
        .env("LMOD_CMD", p.dir.join("lmod"))
        .env("PATH", p.dir.join("tools"))
        .env("EASYBUILD_PREFIX", p.dir.join("no-easybuild"))
        .env_remove("LOADEDMODULES")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let output = text(&output);
    assert!(output.contains("Loading system/CUDA/1"), "{output}");
    assert!(
        output.contains("system/CUDA/2 for nvcc: executable version probe failed"),
        "{output}"
    );
    assert!(
        output.contains("nvcc --version: exit status: 1"),
        "{output}"
    );
    assert!(output.contains("broken CUDA installation"), "{output}");
    assert!(output.contains("missing cuda_runtime.h"), "{output}");
}

#[test]
fn discovers_multiple_lmod_dependencies_without_a_config() {
    use std::os::unix::fs::PermissionsExt;

    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("lmod-discovery");
    p.write("prefix/modules/all/.fixture", "");
    p.write(
        "src/bin/example.cpp",
        "#include <transform3.h>\n#include <archive.hpc>\nint main() { return TRANSFORM + ARCHIVE != 42; }\n",
    );
    for (name, header, definition) in [
        ("transform3", "transform3.h", "#define TRANSFORM 23\n"),
        ("archive", "archive.hpc", "#define ARCHIVE 19\n"),
    ] {
        p.write(&format!("{name}/include/{header}"), definition);
        p.write(
            &format!("{name}/pkgconfig/{name}.pc"),
            &format!(
                "Name: {name}\nDescription: fixture\nVersion: 1\nCflags: -I{}/{name}/include\n",
                p.dir.display(),
            ),
        );
    }
    p.write(
        "broken/pkgconfig/transform3.pc",
        &format!("Name: transform3\nDescription: fixture\nVersion: 3\nCflags: -I{}/transform3/include\nLibs: -lmissing-transform-fixture\n", p.dir.display()),
    );
    p.write(
        "lmod",
        r#"#!/bin/bash
set -eu
case "$2 $3" in
    '-t avail')
        printf '%s\n' math/Transform/1 math/Transform/2 math/Transform/3 >&2
        if [[ ${MODULEPATH-} == "$PWD/prefix/modules/all" ]]; then
            printf '%s\n' io/Archive/1 >&2
        fi
        ;;
    'use '*)
        printf 'export MODULEPATH=%q\n' "$3"
        ;;
    'load math/Transform/1'|'load math/Transform/2')
        if [[ $3 == math/Transform/2 && ! -f allow-second ]]; then
            echo 'export LOADEDMODULES=math/Transform/2'
        else
            printf 'export LOADEDMODULES="$LOADEDMODULES:%s"\n' "$3"
        fi
        echo 'export PKG_CONFIG_PATH="$PWD/transform3/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"'
        ;;
    'load math/Transform/3')
        echo 'export LOADEDMODULES="$LOADEDMODULES:math/Transform/3"'
        echo 'export PKG_CONFIG_PATH="$PWD/broken/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"'
        ;;
    'load io/Archive/1')
        test "${MODULEPATH-}" = "$PWD/prefix/modules/all"
        echo 'export LOADEDMODULES="$LOADEDMODULES:io/Archive/1"'
        echo 'export PKG_CONFIG_PATH="$PWD/archive/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"'
        ;;
    *) exit 1 ;;
esac
"#,
    );
    fs::set_permissions(p.dir.join("lmod"), fs::Permissions::from_mode(0o755)).unwrap();
    let invoke = |args: &[&str]| {
        Command::new(easypp())
            .args(args)
            .current_dir(&p.dir)
            .env("LMOD_CMD", p.dir.join("lmod"))
            .env("LOADEDMODULES", "compiler/Base/1")
            .env("PKG_CONFIG_LIBDIR", p.dir.join("no-system-packages"))
            .env("EASYBUILD_PREFIX", p.dir.join("prefix"))
            .env_remove("MODULEPATH")
            .env_remove("PKG_CONFIG_PATH")
            .env_remove("SLURM_JOB_ID")
            .output()
            .unwrap()
    };
    let run = || invoke(&["run", "--release"]);
    let output = invoke(&["run", "--release", "--verbose"]);
    assert!(output.status.success(), "{}", text(&output));
    let diagnostics = text(&output);
    for line in [
        "math/Transform/1 supplies <transform3.h>: compile and link probe passed",
        "rejecting math/Transform/2 for <transform3.h>: it would unload part of the active stack",
        "rejecting math/Transform/3 for <transform3.h>: compile and link probe failed",
        "missing-transform-fixture",
    ] {
        assert!(diagnostics.contains(line), "{diagnostics}");
    }
    let recorded = fs::read_to_string(p.dir.join("hpc.conf")).unwrap();
    assert!(recorded.contains("io/Archive/1"), "{recorded}");
    assert!(recorded.contains("math/Transform/1"), "{recorded}");
    assert!(!recorded.contains("math/Transform/2"), "{recorded}");
    let replayed = run();
    assert!(replayed.status.success(), "{}", text(&replayed));

    p.remove("hpc.conf");
    p.write("allow-second", "");
    let output = run();
    assert!(!output.status.success(), "{}", text(&output));
    let output = text(&output);
    assert!(
        output.contains("Several Lmod modules supply <transform3.h>"),
        "{output}"
    );
    assert!(
        output.contains("math/Transform/1, math/Transform/2"),
        "{output}"
    );
    assert!(!output.contains("HPC:"), "{output}");
    assert!(!output.contains("missing-transform-fixture"), "{output}");
    assert!(!p.exists("hpc.conf"));

    p.write(
        "src/libs/helper/helper.c",
        "int helper(void) { return 0; }\n",
    );
    p.write("src/tests/smoke.c", "int main(void) { return 0; }\n");
    let output = invoke(&["test", "--release"]);
    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("1 passed; 0 failed"));
    assert!(!p.exists("hpc.conf"));
    fs::rename(
        p.dir.join("src/bin/example.cpp"),
        p.dir.join("src/tests/example.cpp"),
    )
    .unwrap();
    let output = invoke(&["build", "--release", "--libs"]);
    assert!(output.status.success(), "{}", text(&output));
    assert!(p.exists("build/release/lib/libhelper.a"));
    assert!(!p.exists("hpc.conf"));

    let output = invoke(&["build", "--release", "--test"]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("Several Lmod modules supply <transform3.h>"));
}

#[test]
fn provisions_a_unique_easybuild_recipe_after_lmod_misses() {
    use std::os::unix::fs::PermissionsExt;

    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("easybuild-fallback");
    p.write(
        "src/bin/example.cpp",
        "#include <tinyprobe.h>\nint main() { return VALUE != 42; }\n",
    );
    p.write("include/tinyprobe.h", "#define VALUE 42\n");
    p.write(
        "dependency/pkgconfig/tinyprobe.pc",
        &format!(
            "Name: tinyprobe\nDescription: fixture\nVersion: 1\nCflags: -I{}/include\n",
            p.dir.display(),
        ),
    );
    p.write(
        "hpc.conf",
        "# User note\n[slurm]\nnodes = 2 # preserve this\n",
    );
    p.write(
        "tools/lmod",
        r#"#!/bin/bash
set -eu
case "$2 $3" in
    '-t avail')
        if [[ -f ${MODULEPATH-}/installed ]]; then
            echo 'tools/TinyProbe/1-GCCcore-13.2.0' >&2
        fi
        ;;
    'use '*) printf 'export MODULEPATH=%q\n' "$3" ;;
    'load tools/TinyProbe/1-GCCcore-13.2.0')
        test -f "$MODULEPATH/installed"
        echo 'export LOADEDMODULES="$LOADEDMODULES:tools/TinyProbe/1-GCCcore-13.2.0"'
        echo 'export PKG_CONFIG_PATH="$PWD/dependency/pkgconfig"'
        ;;
    *) exit 1 ;;
esac
"#,
    );
    p.write(
        "tools/eb",
        r#"#!/bin/bash
set -eu
recipe=TinyProbe-1-GCCcore-13.2.0.eb
if [[ $1 == --detect-loaded-modules=ignore && $2 == --terse && $3 == --search ]]; then
    printf '%s\n' "$PWD/$recipe" "$PWD/TinyProbe-1-GCCcore-14.2.0.eb"
    if [[ -e multiple-recipes ]]; then
        printf '%s\n' "$PWD/TinyProbe-2-GCCcore-13.2.0.eb"
    fi
    exit 0
fi
dry=false
for arg; do
    case "$arg" in
        --prefix=*) test "${arg#*=}" = "$EASYBUILD_PREFIX" ;;
        --dry-run) dry=true ;;
    esac
done
if "$dry"; then
    printf 'dry-run\n' >> calls
    printf ' * [x] /recipes/GCCcore-13.2.0.eb (module: compiler/GCCcore/13.2.0)\n'
    if [[ -e missing-dependency ]]; then
        printf ' * [ ] /recipes/Other-1.eb (module: lib/Other/1)\n'
    fi
    printf ' * [ ] %s/%s (module: tools/TinyProbe/1-GCCcore-13.2.0)\n' "$PWD" "$recipe"
else
    printf 'install\n' >> calls
    printf 'EasyBuild fixture is building\n'
    sleep 11
    mkdir -p "$EASYBUILD_PREFIX/modules/all"
    touch "$EASYBUILD_PREFIX/modules/all/installed"
fi
"#,
    );
    for tool in ["eb", "lmod"] {
        fs::set_permissions(
            p.dir.join("tools").join(tool),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let run = || {
        Command::new(easypp())
            .args(["build", "--release", "--verbose"])
            .current_dir(&p.dir)
            .env("PATH", &path)
            .env("LMOD_CMD", p.dir.join("tools/lmod"))
            .env("EASYBUILD_PREFIX", p.dir.join("prefix"))
            .env("LOADEDMODULES", "compiler/GCCcore/13.2.0")
            .env_remove("MODULEPATH")
            .env("PKG_CONFIG_LIBDIR", p.dir.join("no-system-packages"))
            .env_remove("PKG_CONFIG_PATH")
            .env_remove("SLURM_JOB_ID")
            .output()
            .unwrap()
    };

    p.write("multiple-recipes", "");
    let ambiguous = run();
    assert!(!ambiguous.status.success(), "{}", text(&ambiguous));
    assert!(
        text(&ambiguous).contains("Several EasyBuild recipes"),
        "{}",
        text(&ambiguous)
    );
    assert!(!p.exists("calls"));
    p.remove("multiple-recipes");

    p.write("missing-dependency", "");
    let unsafe_plan = run();
    assert!(!unsafe_plan.status.success());
    assert!(
        text(&unsafe_plan).contains("cannot safely provision"),
        "{}",
        text(&unsafe_plan)
    );
    assert_eq!(
        fs::read_to_string(p.dir.join("calls")).unwrap(),
        "dry-run\n"
    );
    p.remove("missing-dependency");

    for attempt in 0..2 {
        let output = run();
        assert!(output.status.success(), "{}", text(&output));
        if attempt == 0 {
            let diagnostics = text(&output);
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("EasyBuild fixture is building")
            );
            assert!(
                diagnostics.contains(
                    "still waiting for EasyBuild to install TinyProbe-1-GCCcore-13.2.0.eb"
                ),
                "{diagnostics}"
            );
            assert!(
                diagnostics.contains("searching EasyBuild recipes for <tinyprobe.h>"),
                "{diagnostics}"
            );
            assert!(
                diagnostics.contains(
                    "EasyBuild recipe TinyProbe-1-GCCcore-13.2.0.eb supplies <tinyprobe.h>"
                ),
                "{diagnostics}"
            );
        }
    }
    assert_eq!(
        fs::read_to_string(p.dir.join("calls")).unwrap(),
        "dry-run\ndry-run\ninstall\n"
    );
    let config = fs::read_to_string(p.dir.join("hpc.conf")).unwrap();
    for entry in [
        "# User note",
        "nodes = 2 # preserve this",
        "tools/TinyProbe/1-GCCcore-13.2.0",
        "TinyProbe-1-GCCcore-13.2.0.eb",
    ] {
        assert!(config.contains(entry), "{config}");
    }
}

#[test]
fn host_builds_follow_compilers_and_flags_from_the_environment() {
    if !have("gcc") || !have("g++") {
        return;
    }
    let p = Project::temporary("host-toolchain");
    p.write(
        "src/bin/probe/value.c",
        "int value(void) { return COMMON_VALUE + C_VALUE; }\n",
    );
    p.write(
        "src/bin/probe/main.cpp",
        "extern \"C\" int value();\nint main() { return value() != COMMON_VALUE + CPP_VALUE; }\n",
    );
    let run = |modules| {
        let out = Command::new(easypp())
            .args(["run", "--release", "--verbose"])
            .current_dir(&p.dir)
            .env("CC", "gcc")
            .env("CXX", "g++")
            .env("CPPFLAGS", "-DCOMMON_VALUE=5")
            .env("CFLAGS", "-DC_VALUE=2")
            .env("CXXFLAGS", "-DCPP_VALUE=2")
            .env("LDFLAGS", "-Wl,--build-id=sha1")
            .env("LOADEDMODULES", modules)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    let output = run("compiler/one");
    assert!(output.contains("gcc -std=c17"), "{output}");
    assert!(output.contains("g++ -std=c++23"), "{output}");
    assert!(output.contains("-Wl,--build-id=sha1"), "{output}");
    assert!(!run("compiler/one").contains("Compiling"));
    assert!(run("compiler/two").contains("Compiling"));
}

#[test]
fn uses_compiler_caches_automatically_from_path() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let p = Project::temporary("compiler-cache");
    p.write(
        "src/bin/probe/answer.c",
        "int answer(void) { return 42; }\n",
    );
    p.write(
        "src/bin/probe/main.cpp",
        "extern \"C\" int answer();\nint main() { return answer() != 42; }\n",
    );
    let path = p.dir.join("tools");
    fs::create_dir(&path).unwrap();
    for name in ["clang", "clang++", "ld"] {
        let which = Command::new("sh")
            .args(["-c", "command -v \"$1\"", "sh", name])
            .output()
            .unwrap();
        assert!(which.status.success(), "{name} is required");
        let tool = std::str::from_utf8(&which.stdout).unwrap().trim();
        symlink(tool, path.join(name)).unwrap();
    }

    let run = |args: &[&str], broken: bool| {
        let out = Command::new(easypp())
            .args(args)
            .current_dir(&p.dir)
            .env("PATH", &path)
            .env("TEST_CACHE_BROKEN", if broken { "1" } else { "0" })
            .output()
            .unwrap();
        assert!(out.status.success(), "easypp {args:?}: {}", text(&out));
        text(&out)
    };
    let message = "Missing cached build, building from scratch";
    let build = ["run", "--release", "-j1"];
    assert_eq!(run(&build, false).matches(message).count(), 1);
    assert!(!run(&build, false).contains(message));

    let launcher = r#"#!/bin/sh
set -eu
tool=${0##*/}
case " $* " in
    *' -c '*) ;;
    *) exit 3 ;;
esac
printf '%s %s\n' "$tool" "$1" >>cache-calls
if [ "$TEST_CACHE_BROKEN" = 1 ]; then
    printf '%s: error: cache is offline\n' "$tool" >&2
    exit 2
fi
exec "$@"
"#;
    let mut expected = String::new();
    for name in ["sccache", "ccache"] {
        let tool = format!("tools/{name}");
        p.write(&tool, launcher);
        fs::set_permissions(p.dir.join(tool), fs::Permissions::from_mode(0o755)).unwrap();
        run(&["clean"], false);
        assert!(!run(&build, false).contains(message));
        expected.push_str(&format!("{name} clang\n{name} clang++\n"));
        assert_eq!(
            fs::read_to_string(p.dir.join("cache-calls")).unwrap(),
            expected
        );
    }

    p.remove("tools/ccache");
    run(&["clean"], false);
    let fallback = run(&build, true);
    assert_eq!(
        fallback
            .matches("sccache failed (cache is offline)")
            .count(),
        1
    );
    expected.push_str("sccache clang\n");
    assert_eq!(
        fs::read_to_string(p.dir.join("cache-calls")).unwrap(),
        expected
    );
}

#[test]
fn a_successful_compiler_must_replace_all_build_outputs() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::new("incomplete-outputs");
    p.remove("src");
    p.write("src/bin/hello.c", "int main(void) { return 0; }\n");
    p.ok(&["build", "--release"]);
    let stamp = "build/release/obj/bin/.easypp-stamps/hello.c.o";
    let depfile = "build/release/obj/bin/hello.c.o.d";
    assert!(p.exists(depfile));
    p.remove(stamp);
    p.write(
        "tools/clang",
        r#"#!/bin/sh
while [ "$#" -gt 1 ]; do
    if [ "$1" = -o ]; then
        : >"$2"
        exit 0
    fi
    shift
done
exit 0
"#,
    );
    fs::set_permissions(p.dir.join("tools/clang"), fs::Permissions::from_mode(0o755)).unwrap();
    let original_path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools")).chain(std::env::split_paths(&original_path)),
    )
    .unwrap();
    let out = Command::new(easypp())
        .args(["build", "--release"])
        .current_dir(&p.dir)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains(&format!("did not produce {depfile}")));
    assert!(!p.exists(stamp));

    p.ok(&["run", "--release"]);
    assert!(!p.ok(&["build", "--release"]).contains("Compiling"));
}

#[test]
fn clean_rejects_board_selection_before_removing_outputs() {
    let p = Project::new("clean-board");
    p.write("build/debug/bin/host-program", "existing build");
    let out = p.fails(&["clean", "--board", "mps2-an385"]);
    assert!(
        out.contains("--board selects firmware for easypp build or easypp run"),
        "{out}"
    );
    assert!(p.exists("build/debug/bin/host-program"));
}

#[test]
fn clean_waits_for_the_project_writer_lock() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    let p = Project::new("project-lock");
    p.write("build/debug/marker", "build in progress");
    let held = fs::File::open(&p.dir).unwrap();
    held.lock().unwrap();
    let mut clean = Command::new(easypp())
        .arg("clean")
        .current_dir(p.dir.join("src/bin"))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(clean.stderr.take().unwrap());
    let mut message = String::new();
    stderr.read_line(&mut message).unwrap();
    assert!(
        message.contains("for another easypp operation"),
        "{message}"
    );
    assert!(p.exists("build/debug/marker"));
    drop(held);
    assert!(clean.wait().unwrap().success());
    assert!(!p.exists("build"));
}

#[test]
fn a_compiler_keeps_the_lock_when_easypp_is_killed() {
    use std::fs::TryLockError;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let p = Project::new("interrupted-writer");
    p.remove("src");
    p.write("src/bin/hello.c", "int main(void) { return 0; }\n");
    let compiler = Command::new("sh")
        .args(["-c", "command -v clang"])
        .output()
        .unwrap();
    assert!(compiler.status.success());
    let compiler = std::str::from_utf8(&compiler.stdout).unwrap().trim();
    p.write(
        "tools/clang",
        r#"#!/bin/sh
for arg do
    if [ "$arg" = -c ]; then
        : >compiler-started
        tries=0
        while [ ! -e compiler-release ] && [ "$tries" -lt 1500 ]; do
            sleep .02
            tries=$((tries + 1))
        done
        exit 1
    fi
done
exec "$REAL_CLANG" "$@"
"#,
    );
    fs::set_permissions(p.dir.join("tools/clang"), fs::Permissions::from_mode(0o755)).unwrap();
    let original_path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools")).chain(std::env::split_paths(&original_path)),
    )
    .unwrap();
    let log = fs::File::create(p.dir.join("interrupted.log")).unwrap();
    let mut build = Command::new(easypp())
        .args(["build", "--release"])
        .current_dir(&p.dir)
        .env("PATH", path)
        .env("REAL_CLANG", compiler)
        .stderr(Stdio::from(log))
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let compiler_reported_progress = || {
        fs::read_to_string(p.dir.join("interrupted.log"))
            .unwrap_or_default()
            .contains("still producing build/release/obj/bin/hello.c.o")
    };
    while !compiler_reported_progress()
        && build.try_wait().unwrap().is_none()
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    build.kill().unwrap();
    build.wait().unwrap();
    let competing_writer = fs::File::open(&p.dir).unwrap();
    let acquired = competing_writer.try_lock();
    p.write("compiler-release", "");
    assert!(
        p.exists("compiler-started") && compiler_reported_progress(),
        "{}",
        fs::read_to_string(p.dir.join("interrupted.log")).unwrap()
    );
    assert!(matches!(acquired, Err(TryLockError::WouldBlock)));
    p.ok(&["clean"]);
}

#[test]
fn tests_can_invoke_easypp_after_building() {
    let p = Project::new("nested-test");
    p.write(
        "src/tests/nested.c",
        r#"
#include <unistd.h>
int main(int argc, char** argv) {
    if (argc != 2) return 1;
    execl(argv[1], argv[1], "info", (char*)0);
    return 1;
}
"#,
    );
    let out = p.ok(&["test", "nested", "--timeout", "6", "--", easypp()]);
    assert!(out.contains("1 passed; 0 failed"), "{out}");
}

#[test]
fn pruning_leaves_files_in_linked_directories_alone() {
    use std::os::unix::fs::symlink;

    let p = Project::new("prune-links");
    p.write("keep/notes.txt", "keep these notes");
    p.ok(&["build"]);
    symlink(
        p.dir.join("keep"),
        p.dir.join("build/debug/obj/stale-directory"),
    )
    .unwrap();
    p.ok(&["build"]);
    assert_eq!(
        fs::read_to_string(p.dir.join("keep/notes.txt")).unwrap(),
        "keep these notes"
    );

    p.remove("build");
    p.write("relocated/debug/obj/provided.txt", "keep this file");
    symlink(p.dir.join("relocated"), p.dir.join("build")).unwrap();
    p.ok(&["build"]);
    assert_eq!(
        fs::read_to_string(p.dir.join("relocated/debug/obj/provided.txt")).unwrap(),
        "keep this file"
    );
}

#[test]
fn debug_builds_catch_memory_errors() {
    let p = Project::new("asan");
    p.write(
        "src/bin/hello.cpp",
        "#include <vector>\nint main(int argc, char**) { std::vector<int> v(2); return v.data()[argc + 1]; }\n",
    );
    let out = p.fails(&["run"]);
    assert!(
        out.contains("AddressSanitizer: heap-buffer-overflow"),
        "{out}"
    );
    // Release builds have no sanitizers.
    p.ok(&["build", "--release"]);
}

#[test]
fn explains_undefined_references() {
    let p = Project::new("hints");
    p.write("src/libs/m/m.hpp", "#pragma once\nint twice(int);\n")
        .write("src/libs/m/m.cpp", "#include \"m.hpp\"\n")
        .write(
            "src/bin/hello.cpp",
            "#include \"m/m.hpp\"\n#include <math.h>\n#include <stdio.h>\nint main() { return twice(1); }\n",
        );
    let out = p.fails(&["build"]);
    assert!(
        out.contains("is declared in src/libs/m/m.hpp but no .cpp file defines it"),
        "{out}"
    );
    assert!(
        out.contains("System libraries inferred for this target: <math.h> → -lm."),
        "{out}"
    );
    assert!(
        out.contains("Headers found without an inferred library: <stdio.h>."),
        "{out}"
    );
}

#[test]
fn tests_run_in_parallel_with_a_timeout() {
    let p = Project::new("tests");
    p.write("src/tests/fails_test.cpp", "#include <cstdio>\nint main() { std::puts(\"boom\"); return 1; }\n")
        .write(
            "src/tests/hangs_test.cpp",
            "#include <thread>\nint main() { for (;;) std::this_thread::sleep_for(std::chrono::seconds(1)); }\n",
        );
    let args = ["test", "--timeout", "2", "--results", "results.json"];
    let out = p.fails(&args);
    assert!(out.contains("hangs_test ... TIMEOUT"), "{out}");
    assert!(
        out.contains("---- fails_test (exit code 1) ----\nboom"),
        "{out}"
    );
    assert!(out.contains("1 passed; 2 failed"), "{out}");
    let path = p.dir.join("results.json");
    let written = fs::read(&path).unwrap();
    let results: serde_json::Value = serde_json::from_slice(&written).unwrap();
    assert_eq!(results["schema_version"], 1);
    assert_eq!(results["status"], "completed");
    assert_eq!(results["passed"], false);
    assert_eq!(results["not_run"], 0);
    let tests = results["tests"].as_array().unwrap();
    assert_eq!(tests.len(), 3);
    assert_eq!(tests[0]["name"], "fails_test");
    assert_eq!(tests[0]["outcome"], "failed");
    assert_eq!(tests[0]["exit_code"], 1);
    assert_eq!(tests[0]["output"], "boom\n");
    assert_eq!(tests[1]["name"], "greeting_test");
    assert_eq!(tests[1]["outcome"], "passed");
    assert_eq!(tests[2]["name"], "hangs_test");
    assert_eq!(tests[2]["outcome"], "timed_out");
    assert!(tests[2]["exit_code"].is_null());

    let out = p.fails(&args);
    assert!(out.contains("test results file already exists"), "{out}");
    assert!(!out.contains("running 3 tests"), "{out}");
    assert_eq!(fs::read(path).unwrap(), written);

    p.fails(&["test", "--timeout", "2", "--results", "feedback.md"]);
    let feedback = fs::read_to_string(p.dir.join("feedback.md")).unwrap();
    assert!(feedback.starts_with("# Test results\n\n**Failed**"));
    assert!(feedback.contains("1 passed, 1 failed, 1 timed out"));
    assert!(feedback.contains("### fails\\_test\n\nFailed (exit code 1)"));
    assert!(feedback.contains("\n    boom\n"));
    assert!(feedback.contains("### greeting\\_test\n\nPassed"));
    assert!(feedback.contains("### hangs\\_test\n\nTimed out"));
}

#[test]
fn test_results_record_setup_and_build_errors() {
    let p = Project::temporary("test-results-errors");
    p.write("src/tests/check.cpp", "int main() { # }\n");
    for (args, path, phase, message) in [
        (
            &[
                "test",
                "--frozen",
                "missing.json",
                "--results",
                "setup.json",
            ][..],
            "setup.json",
            "setup",
            "cannot read frozen build report",
        ),
        (
            &["test", "--release", "--results", "build.json"][..],
            "build.json",
            "build",
            "failed to compile",
        ),
    ] {
        let output = p.fails(args);
        assert!(output.contains(message), "{output}");
        assert!(!output.contains("running 1 test"), "{output}");
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(p.dir.join(path)).unwrap()).unwrap();
        assert_eq!(report["status"], "error");
        assert_eq!(report["passed"], false);
        assert_eq!(report["error"]["phase"], phase);
        assert!(
            report["error"]["message"]
                .as_str()
                .unwrap()
                .contains(message)
        );
        assert_eq!(report["tests"], serde_json::json!([]));

        let markdown = format!("{phase}.md");
        let mut args = args.to_vec();
        *args.last_mut().unwrap() = &markdown;
        p.fails(&args);
        let feedback = fs::read_to_string(p.dir.join(markdown)).unwrap();
        assert!(feedback.contains(&format!("**Error during {phase}**")));
        assert!(
            feedback
                .lines()
                .any(|line| line.starts_with("    ") && line.contains(message))
        );
    }
}

#[test]
fn tests_reap_helpers_without_waiting_for_inherited_output_pipes() {
    if !have("timeout") {
        return;
    }
    let p = Project::new("test-helpers");
    p.remove("src/tests");
    let helper = "#include <sys/types.h>\n#include <unistd.h>\nint main(void) {\n\
        pid_t child = fork();\n\
        if (child < 0) return 1;\n\
        if (child == 0) { sleep(12); return 0; }\n";
    p.write("src/tests/returns.c", &format!("{helper}return 0;\n}}\n"))
        .write(
            "src/tests/waits.c",
            &format!("{helper}sleep(12);\nreturn 0;\n}}\n"),
        );
    let out = Command::new("timeout")
        .args([
            "8s",
            easypp(),
            "test",
            "--no-sanitize",
            "--timeout",
            "1",
            "-j2",
        ])
        .current_dir(&p.dir)
        .output()
        .unwrap();
    let output = text(&out);
    assert_eq!(out.status.code(), Some(1), "{output}");
    assert!(output.contains("waits ... TIMEOUT"), "{output}");
    assert!(output.contains("1 passed; 1 failed"), "{output}");
}

#[test]
fn test_failure_output_is_bounded_per_stream() {
    let p = Project::new("test-output");
    p.write(
        "src/tests/noisy.c",
        r#"
#include <stdio.h>
int main(void) {
    static char block[4096];
    if (fputs("stdout prefix\n", stdout) == EOF || fputs("stderr prefix\n", stderr) == EOF) return 2;
    for (int i = 0; i < 160; ++i) {
        if (fwrite(block, 1, sizeof block, stdout) != sizeof block) return 2;
    }
    return 1;
}
"#,
    );
    let out = p.fails(&["test", "noisy", "--no-sanitize"]);
    assert!(out.contains("stdout prefix") && out.contains("stderr prefix"));
    assert!(out.contains("[easypp: stdout truncated"));
    assert!(out.len() < 300 * 1024);
}

#[test]
fn fmt_check_reports_and_fmt_fixes() {
    if !have("clang-format") {
        return;
    }
    let p = Project::new("fmt");
    p.ok(&["fmt", "--check"]);
    p.write(
        "src/bin/hello.cpp",
        "int main(){if(true)return 0;return 1;}\n",
    );
    p.fails(&["fmt", "--check"]);
    p.ok(&["fmt"]);
    p.ok(&["fmt", "--check"]);
    let code = fs::read_to_string(p.dir.join("src/bin/hello.cpp")).unwrap();
    assert!(code.contains("if (true) {"), "{code}");
}

#[test]
fn generated_project_files_replace_links_without_overwriting_their_targets() {
    use std::os::unix::fs::symlink;

    let p = Project::new("generated-links");
    p.write("notes.txt", "keep these notes");
    for name in ["compile_commands.json", "CMakeLists.txt"] {
        symlink("notes.txt", p.dir.join(name)).unwrap();
    }
    p.ok(&["build"]);
    assert!(
        p.fails(&["export-cmake"])
            .contains("CMakeLists.txt already exists")
    );
    p.ok(&["export-cmake", "--force"]);
    assert_eq!(
        fs::read_to_string(p.dir.join("notes.txt")).unwrap(),
        "keep these notes"
    );
    for name in ["compile_commands.json", "CMakeLists.txt"] {
        assert!(fs::symlink_metadata(p.dir.join(name)).unwrap().is_file());
    }
}

#[test]
fn export_cmake_builds() {
    if !have("cmake") || !have("ninja") {
        return;
    }
    let p = Project::new("cmake");
    p.write(
        "src/libs/greeting/extra (notes) \"copy\".cpp",
        "int exported_helper() { return 1; }\n",
    );
    p.ok(&["export-cmake"]);
    p.fails(&["export-cmake"]); // no overwrite without --force
    let cmake = |args: &[&str]| {
        let out = Command::new("cmake")
            .args(args)
            .current_dir(&p.dir)
            .env("CC", "clang")
            .env("CXX", "clang++")
            .output()
            .unwrap();
        assert!(out.status.success(), "cmake {args:?}:\n{}", text(&out));
    };
    cmake(&["-S", ".", "-B", "build-cmake", "-G", "Ninja"]);
    cmake(&["--build", "build-cmake"]);
    let out = Command::new("ctest")
        .args(["--test-dir", "build-cmake"])
        .current_dir(&p.dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn cmake_export_rejects_names_cmake_cannot_represent() {
    let p = Project::new("cmake-names");
    p.write("src/bin/another program.cpp", "int main() {}\n");
    let out = p.fails(&["export-cmake"]);
    assert!(out.contains("cannot export \"another program\" as a CMake name"));
    assert!(!p.exists("CMakeLists.txt"));

    p.remove("src/bin/another program.cpp");
    p.write(
        "src/libs/greeting/chapter;notes.cpp",
        "int helper() { return 1; }\n",
    );
    let out = p.fails(&["export-cmake"]);
    assert!(out.contains("as a literal CMake argument"));
    assert!(!p.exists("CMakeLists.txt"));
}

#[test]
fn kernel_build_checks_paths_before_running_make() {
    let p = Project::temporary("kernel-paths");
    p.write(
        "src/kernel-module/sample.c",
        "module_init(start); module_exit(stop); MODULE_LICENSE(\"GPL\");",
    );
    p.write("kernel tree/include/config/auto.conf", "CONFIG_ARM64=y\n");
    p.write("kernel tree/include/config/kernel.release", "6.12.0\n");
    let kernel = p.dir.join("kernel tree");
    let sysroot = p.dir.to_str().unwrap();
    let output = p.fails(&[
        "build",
        "--target",
        "aarch64-linux-gnu",
        "--kernel-build",
        kernel.to_str().unwrap(),
        "--sysroot",
        sysroot,
    ]);
    assert!(
        output.contains("Kbuild cannot safely use directory") && output.contains("kernel tree"),
        "{output}"
    );
    assert!(!p.exists("build"));
}

#[test]
fn kernel_build_replaces_incomplete_kbuild_outputs() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::temporary("kernel-recovery");
    p.write(
        "src/kernel-module/sample.c",
        "module_init(start); module_exit(stop); MODULE_LICENSE(\"GPL\");",
    );
    p.write("kernel/include/config/auto.conf", "CONFIG_ARM64=y\n");
    p.write("kernel/include/config/kernel.release", "6.12.0\n");
    p.write(
        "tools/make",
        r#"#!/bin/sh
set -eu
for arg do
    case "$arg" in M=*) stage=${arg#M=} ;; esac
done
if [ "$FAIL_KBUILD" = 1 ]; then
    : >"$stage/incomplete.o"
    exit 1
fi
[ ! -e "$stage/incomplete.o" ]
: >"$stage/sample.ko"
printf 'built\n' >>"$stage/reused"
cp "$stage/reused" kernel-build-calls
"#,
    );
    fs::set_permissions(p.dir.join("tools/make"), fs::Permissions::from_mode(0o755)).unwrap();
    let original_path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools")).chain(std::env::split_paths(&original_path)),
    )
    .unwrap();
    let build = |fail| {
        Command::new(easypp())
            .args(["build", "--target", "aarch64-linux-gnu", "--kernel-build"])
            .arg(p.dir.join("kernel"))
            .arg("--sysroot")
            .arg(&p.dir)
            .current_dir(&p.dir)
            .env("PATH", &path)
            .env("FAIL_KBUILD", if fail { "1" } else { "0" })
            .output()
            .unwrap()
    };
    let failed = build(true);
    assert!(!failed.status.success() && text(&failed).contains("Kbuild failed"));
    for _ in 0..2 {
        let recovered = build(false);
        assert!(recovered.status.success(), "{}", text(&recovered));
    }
    assert_eq!(
        fs::read_to_string(p.dir.join("kernel-build-calls")).unwrap(),
        "built\nbuilt\n"
    );
}

#[test]
fn firmware_runs_cpp_constructors_and_allows_custom_startup() {
    if ![
        "arm-none-eabi-gcc",
        "arm-none-eabi-g++",
        "qemu-system-arm",
        "timeout",
    ]
    .into_iter()
    .all(have)
    {
        return;
    }
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/firmware-ticker");
    let project = Project::copy_example(&example);
    let run_qemu = || {
        let out = Command::new("timeout")
            .args(["5s", easypp(), "run", "--board", "mps2-an385"])
            .current_dir(&project.dir)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(124), "{}", text(&out));
        text(&out)
    };
    project.ok(&["build", "--board", "mps2-an385"]);
    let first = run_qemu();
    assert!(
        first.contains("startup checks passed") && first.contains("tick\r\n"),
        "{first}"
    );

    project.write(
        "src/firmware/mps2-an385/startup/reset.s",
        r#"
        .syntax unified
        .thumb
        .section .isr_vector,"a",%progbits
        .word __stack_top, Reset_Handler
        .text
        .global Reset_Handler
        .thumb_func
    Reset_Handler:
        movs r0, #42
        bl main
    1:  wfi
        b 1b
    "#,
    );
    project.write(
        "src/firmware/mps2-an385/main.cpp",
        r#"
        #include "registers.hpp"
        int main(unsigned marker) {
            register_at(uart0::baud_divider) = 217;
            register_at(uart0::control) = uart0::tx_enable;
            register_at(uart0::data) = marker == 42 ? 'Y' : 'N';
            return 0;
        }
    "#,
    );
    project.ok(&["build"]);
    assert!(run_qemu().starts_with('Y'));
}

#[test]
fn examples_build_and_pass_their_tests() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut examples: Vec<_> = fs::read_dir(examples)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.join("src").is_dir())
        .collect();
    examples.sort();
    assert!(!examples.is_empty());
    let mut failures = Vec::new();
    for example in examples {
        let name = example.file_name().unwrap().to_string_lossy();
        eprintln!("Checking example {name}");
        let project = Project::copy_example(&example);
        if project.exists("src/kernel-module") {
            let release = Command::new("uname").arg("-r").output().unwrap();
            let headers = Path::new("/lib/modules")
                .join(String::from_utf8_lossy(&release.stdout).trim())
                .join("build/Makefile");
            if !have("make") || !headers.is_file() {
                eprintln!(
                    "Checking only the user-space targets in {name}; kernel build tools or headers are missing"
                );
                project.remove("src/kernel-module");
            }
        }
        if project.exists("src/firmware")
            && !(have("arm-none-eabi-gcc") && have("arm-none-eabi-g++"))
        {
            eprintln!(
                "Checking only the host targets in {name}; the bare-metal toolchain is missing"
            );
            project.remove("src/firmware");
        }
        let mut commands = vec![vec!["build", "-j4"], vec!["test", "-j4"]];
        if project.exists("conanfile.txt") {
            for args in &mut commands {
                args.push("--release");
            }
        }
        if matches!(name.as_ref(), "blockfall" | "life" | "asio-kv" | "qt-tasks") {
            if have("clang-format") {
                commands.push(vec!["fmt", "--check"]);
            }
            if have("clang-tidy") {
                commands.push(vec!["lint", "-j4"]);
            }
        }
        for args in &commands {
            let out = project.run(args);
            if !out.status.success() {
                failures.push(format!("{name}: easypp {args:?}\n{}", text(&out)));
                break;
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn cuda_setup_errors_explain_how_to_fix_the_toolchain() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::new("cuda-setup");
    p.remove("src");
    p.write("src/bin/demo.cu", "int main() { return 0; }\n");
    fs::create_dir_all(p.dir.join("toolkit/bin")).unwrap();
    let build = || {
        let out = Command::new(easypp())
            .args(["build", "--release"])
            .current_dir(&p.dir)
            .env("PATH", p.dir.join("toolkit/bin"))
            .output()
            .unwrap();
        assert!(!out.status.success(), "{}", text(&out));
        text(&out)
    };
    let missing = build();
    assert!(
        missing.contains("Install the toolkit or add its bin directory to PATH"),
        "{missing}"
    );
    p.write(
        "toolkit/bin/nvcc",
        r#"#!/bin/sh
if [ "$1" = --list-gpu-code ]; then
  printf 'sm_75\n'
  exit 0
fi
printf 'crt/host_config.h:42: error: #error -- unsupported GNU version!\n' >&2
exit 1
"#,
    );
    fs::set_permissions(
        p.dir.join("toolkit/bin/nvcc"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let incomplete = build();
    assert!(
        incomplete.contains("missing cuda_runtime.h")
            && incomplete.contains("CUDA development files"),
        "{incomplete}"
    );
    p.write("toolkit/include/cuda_runtime.h", "");
    let incomplete = build();
    assert!(
        incomplete.contains("missing libcudart.so")
            && incomplete.contains("CUDA development files"),
        "{incomplete}"
    );
    p.write("toolkit/lib64/libcudart.so", "");
    let unsupported = build();
    assert!(
        unsupported.contains("unsupported GNU version"),
        "{unsupported}"
    );
    assert!(unsupported.contains("set NVCC_CCBIN"), "{unsupported}");
}

#[test]
fn cuda_builds_a_library_and_rebuilds_when_a_header_changes() {
    use std::os::unix::fs::PermissionsExt;

    if !have("nvcc") {
        eprintln!("Skipping CUDA smoke test: nvcc is not on PATH");
        return;
    }
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cuda");
    let p = Project::copy_example(&fixture);
    assert!(p.ok(&["info"]).contains("choose on first CUDA build"));
    let output = Command::new("nvcc")
        .arg("--list-gpu-code")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output));
    let capability: u16 = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .filter_map(|code| code.strip_prefix("sm_")?.parse().ok())
        .min()
        .unwrap();
    let architecture = format!("sm_{capability}");
    p.write(
        "tools/nvidia-smi",
        &format!(
            "#!/bin/sh\nprintf 'Fixture GPU, {}.{}\\n'\n",
            capability / 10,
            capability % 10
        ),
    );
    fs::set_permissions(
        p.dir.join("tools/nvidia-smi"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let first = Command::new(easypp())
        .args(["run", "-j4", "-v"])
        .current_dir(&p.dir)
        .env("PATH", path)
        .env_remove("CUDA_VISIBLE_DEVICES")
        .output()
        .unwrap();
    assert!(first.status.success(), "{}", text(&first));
    let first = text(&first);
    assert!(first.contains("CUDA runtime"), "{first}");
    assert!(first.contains(&format!("-arch={architecture}")), "{first}");
    assert!(first.contains("Device linking demo"), "{first}");
    assert!(
        p.ok(&["info", "--no-cache"])
            .contains(&format!("CUDA architecture: {architecture}"))
    );
    let invalid_architecture = p.fails(&["cuda-arch", "sm_9999"]);
    assert!(
        invalid_architecture.contains("unsupported CUDA architecture"),
        "{invalid_architecture}"
    );
    assert!(
        p.ok(&["info"])
            .contains(&format!("CUDA architecture: {architecture}"))
    );
    let noop = p.ok(&["build", "-j4"]);
    assert!(
        !noop.contains("Compiling") && !noop.contains("Device linking"),
        "{noop}"
    );
    p.write(
        "src/libs/device/answer.cuh",
        "#pragma once\nconstexpr int answer = 40 + 2;\n",
    );
    let rebuilt = p.ok(&["run", "-j4"]);
    assert!(rebuilt.contains("Compiling src/libs/device/device.cu"));
    assert!(rebuilt.contains("Device linking demo"));
    assert!(rebuilt.contains("CUDA runtime"));
    let host_source = "src/bin/demo.cpp";
    let host_text = fs::read_to_string(p.dir.join(host_source)).unwrap();
    p.write(host_source, &format!("{host_text}\n// Host-only edit.\n"));
    let rebuilt = p.ok(&["build", "-j4"]);
    assert!(
        rebuilt.contains("Compiling src/bin/demo.cpp") && !rebuilt.contains("Device linking"),
        "{rebuilt}"
    );
    if have("cmake") && have("ninja") {
        p.ok(&["export-cmake"]);
        let cmake = fs::read_to_string(p.dir.join("CMakeLists.txt")).unwrap();
        assert!(cmake.contains(&format!("CMAKE_CUDA_ARCHITECTURES {capability}")));
        for args in [
            &["-S", ".", "-B", "build-cmake", "-G", "Ninja"][..],
            &["--build", "build-cmake", "-j4"],
        ] {
            let out = Command::new("cmake")
                .args(args)
                .current_dir(&p.dir)
                .env("CC", "clang")
                .env("CXX", "clang++")
                .output()
                .unwrap();
            assert!(out.status.success(), "cmake {args:?}:\n{}", text(&out));
        }
        let out = Command::new(p.dir.join("build-cmake/demo"))
            .output()
            .unwrap();
        assert!(
            out.status.success() && text(&out).contains("CUDA runtime"),
            "{}",
            text(&out)
        );
    }
    let configured = p.ok(&["cuda-arch", "default"]);
    assert!(configured.contains("CUDA architecture default") && !configured.contains("Compiling"));
    assert!(p.ok(&["info"]).contains("CUDA architecture: default"));
    let rebuilt = p.ok(&["build", "-j4"]);
    assert!(
        rebuilt.contains("Compiling src/libs/device/device.cu"),
        "{rebuilt}"
    );
    assert!(rebuilt.contains("Device linking demo"), "{rebuilt}");
    assert!(!rebuilt.contains("Compiling src/bin/demo.cpp"), "{rebuilt}");
}

#[test]
#[ignore = "requires Qt 6 base development tools"]
fn qt_designer_form_with_multiline_root_builds() {
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/qt-tasks");
    let p = Project::copy_example(&example);
    let form = "src/libs/window/mainwindow.ui";
    let text = fs::read_to_string(p.dir.join(form)).unwrap();
    p.write(form, &text.replace("<ui version", "<ui\n version"));
    p.ok(&["build", "-j4"]);
    assert!(p.exists("build/debug/bin/tasks"));
}

#[test]
#[ignore = "requires Qt 6 declarative development tools and Qt Quick runtime modules"]
fn qt_qml_resources_build_and_regenerate() {
    let p = Project::new("qt-qml");
    p.remove("src");
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/qt-qml/src");
    assert!(
        Command::new("cp")
            .arg("-R")
            .arg(example)
            .arg(&p.dir)
            .status()
            .unwrap()
            .success()
    );
    let source = "src/bin/qml-counter/main.cpp";
    let main = fs::read_to_string(p.dir.join(source)).unwrap();
    let checks = r#"    if (!QFile::exists(label_resource) || !QFile::exists(":/custom/Legacy.qml")
        || QFile::exists(":/Legacy.qml")) {
        return 1;
    }
    QQmlApplicationEngine engine;"#;
    let main = main.replace("    QQmlApplicationEngine engine;", checks);
    p.write(
        source,
        &format!("#include <QtCore/QFile>\n#include \"labels/labels.hpp\"\n{main}"),
    );
    p.write(
        "src/libs/labels/labels.hpp",
        "#pragma once\ninline constexpr auto label_resource = \":/libs/labels/Label.qml\";\n",
    );
    p.write("src/libs/labels/Label.qml", "import QtQuick\nText {}\n");
    p.write(
        "src/bin/qml-counter/Legacy.qml",
        "import QtQuick\nItem {}\n",
    );
    p.write(
        "src/bin/qml-counter/custom.qrc",
        "<RCC><qresource prefix=\"/custom\"><file>Legacy.qml</file></qresource></RCC>\n",
    );

    let run = |command: &Path, args: &[&str]| {
        let out = Command::new(command)
            .args(args)
            .current_dir(&p.dir)
            .env("QT_QPA_PLATFORM", "offscreen")
            .env("CC", "clang")
            .env("CXX", "clang++")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{command:?} {args:?}:\n{}",
            text(&out)
        );
        text(&out)
    };
    let build_and_run = || run(Path::new(easypp()), &["run", "--release", "--", "--check"]);
    assert!(build_and_run().contains("rcc (QML)"));
    assert!(!build_and_run().contains("rcc (QML)"));
    p.write(
        "src/bin/qml-counter/qml/labels.js",
        "function counterText(count) { return ['Count:', count].join(' ') }\n",
    );
    assert!(build_and_run().contains("rcc (QML)"));
    assert!(!build_and_run().contains("rcc (QML)"));

    if have("cmake") && have("ninja") {
        p.ok(&["export-cmake"]);
        run(
            Path::new("cmake"),
            &[
                "-S",
                ".",
                "-B",
                "build-cmake",
                "-G",
                "Ninja",
                "-DCMAKE_BUILD_TYPE=Release",
            ],
        );
        run(Path::new("cmake"), &["--build", "build-cmake"]);
        run(Path::new("./build-cmake/qml-counter"), &["--check"]);
    }
}

#[test]
#[ignore = "requires Qt 6 declarative tools, Qt Quick, and clang-tidy"]
fn qt_qml_named_module_registers_and_lints_cpp_types() {
    let p = Project::new("qt-qml-module");
    p.remove("src");
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/qt-qml-module/src");
    assert!(
        Command::new("cp")
            .arg("-R")
            .arg(example)
            .arg(&p.dir)
            .status()
            .unwrap()
            .success()
    );
    let run = |command: &Path, args: &[&str]| {
        let out = Command::new(command)
            .args(args)
            .current_dir(&p.dir)
            .env("QT_QPA_PLATFORM", "offscreen")
            .env("CC", "clang")
            .env("CXX", "clang++")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{command:?} {args:?}:\n{}",
            text(&out)
        );
        text(&out)
    };
    let easypp = Path::new(easypp());
    let build = || run(easypp, &["run", "--release", "--", "--check"]);
    assert!(build().contains("qmltyperegistrar"));
    assert!(!build().contains("Generating"));
    let header = "src/bin/qml-counter/Counter.hpp";
    let contents = fs::read_to_string(p.dir.join(header)).unwrap();
    p.write(
        header,
        &contents.replace("QML_ELEMENT", "QML_NAMED_ELEMENT(Counter)"),
    );
    assert!(build().contains("qmltyperegistrar"));
    assert!(run(easypp, &["lint", "--release"]).contains("QML in qml-counter"));
    if have("cmake") && have("ninja") {
        p.ok(&["export-cmake"]);
        run(
            Path::new("cmake"),
            &[
                "-S",
                ".",
                "-B",
                "build-cmake",
                "-G",
                "Ninja",
                "-DCMAKE_BUILD_TYPE=Release",
            ],
        );
        run(Path::new("cmake"), &["--build", "build-cmake"]);
        run(Path::new("./build-cmake/qml-counter"), &["--check"]);
    }
    let main = "src/bin/qml-counter/qml/Main.qml";
    let contents = fs::read_to_string(p.dir.join(main)).unwrap();
    p.write(
        main,
        &contents.replace("counter.value", "counter.missingProperty"),
    );
    let diagnostics = p.fails(&["lint", "--release"]);
    assert!(
        diagnostics.contains("src/bin/qml-counter/qml/Main.qml"),
        "{diagnostics}"
    );
    assert!(diagnostics.contains("missingProperty"), "{diagnostics}");

    p.write(main, &format!("import Easypp.Fixture.Missing\n{contents}"));
    let out = Command::new(easypp)
        .args(["run", "--release", "--", "--check"])
        .current_dir(&p.dir)
        .env("QT_QPA_PLATFORM", "offscreen")
        .env_remove("QT_FORCE_STDERR_LOGGING")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let diagnostics = text(&out);
    assert!(
        diagnostics.contains("module \"Easypp.Fixture.Missing\" is not installed"),
        "{diagnostics}"
    );
    assert!(
        diagnostics.contains("QML module 'Easypp.Fixture.Missing' was unavailable at runtime"),
        "{diagnostics}"
    );
    assert!(diagnostics.contains("QML_IMPORT_PATH"), "{diagnostics}");
}

/// Exercises real KConfig output, including its generated Q_OBJECT class,
/// transitive library headers, schema edits and recovery of either output.
#[test]
#[ignore = "requires Qt6 and KDE Frameworks 6 development tools"]
fn kde_kconfig_incremental_build() {
    let p = Project::new("kconfig");
    p.write(
        "src/libs/prefs/options.kcfgc",
        "File=options.kcfg\nClassName=Options\nSingleton=true\nGenerateProperties=true\n",
    );
    let schema = |n| {
        format!(
            r#"<?xml version="1.0"?><kcfg xmlns="http://www.kde.org/standards/kcfg/1.0"><kcfgfile name="easypp-test"/><group name="General"><entry name="Count" type="Int"><default>{n}</default></entry></group></kcfg>"#
        )
    };
    p.write("src/libs/prefs/options.kcfg", &schema(7));
    p.write(
        "src/libs/prefs/prefs.h",
        "#pragma once\n#include \"options.h\"\nint count();\n",
    );
    p.write(
        "src/libs/prefs/prefs.cpp",
        "#include \"prefs.h\"\nint count() { return Options::count(); }\n",
    );
    p.write("src/bin/check.cpp", "#include <QCoreApplication>\n#include <cstdlib>\n#include \"prefs/prefs.h\"\nint main(int argc, char **argv) { QCoreApplication app(argc, argv); return count() == std::atoi(argv[1]) ? 0 : 1; }\n");
    let first = p.ok(&["run", "check", "--", "7"]);
    assert!(first.contains("kconfig"), "{first}");
    assert!(!p.ok(&["build"]).contains("Generating"));
    p.write("src/libs/prefs/options.kcfg", &schema(9));
    assert!(p.ok(&["run", "check", "--", "9"]).contains("Generating"));
    p.remove("build/debug/gen/libs/prefs/options.h");
    assert!(p.ok(&["run", "check", "--", "9"]).contains("Generating"));
    p.remove("build/debug/gen/libs/prefs/options.cpp");
    assert!(p.ok(&["run", "check", "--", "9"]).contains("Generating"));
    p.write(
        "src/libs/prefs/options.kcfgc",
        "File=missing.kcfg\nClassName=Options\n",
    );
    assert!(p.fails(&["build"]).contains("does not exist"));
}

#[test]
#[ignore = "requires GLib development tools"]
fn glib_resources_build_and_regenerate() {
    let p = Project::new("glib-resources");
    p.remove("src/bin/hello.cpp");
    p.write("src/bin/check/app.gresource.xml",
        "<gresources><gresource prefix=\"/demo\"><file>message &amp; data.txt</file></gresource></gresources>\n");
    let resource = "src/bin/check/message & data.txt";
    p.write(resource, &"a".repeat(6_000));
    p.write(
        "src/bin/check/main.c",
        r#"
#include <gio/gio.h>
int main(void) {
    GBytes *bytes = g_resources_lookup_data("/demo/message & data.txt", 0, NULL);
    if (!bytes) return 1;
    g_bytes_unref(bytes);
    return 0;
}
"#,
    );
    assert!(p.ok(&["run", "check"]).contains("glib-compile-resources"));
    assert!(!p.ok(&["build"]).contains("Generating"));
    p.write(resource, &"b".repeat(6_000));
    assert!(p.ok(&["run", "check"]).contains("glib-compile-resources"));
    assert!(!p.ok(&["build"]).contains("Generating"));

    if have("cmake") && have("ninja") {
        p.ok(&["export-cmake"]);
        let cmake = |args: &[&str]| {
            let out = Command::new("cmake")
                .args(args)
                .current_dir(&p.dir)
                .env("CC", "clang")
                .env("CXX", "clang++")
                .output()
                .unwrap();
            assert!(out.status.success(), "cmake {args:?}:\n{}", text(&out));
            text(&out)
        };
        cmake(&["-S", ".", "-B", "build-cmake", "-G", "Ninja"]);
        assert!(cmake(&["--build", "build-cmake"]).contains("Generating"));
        assert!(!cmake(&["--build", "build-cmake"]).contains("Generating"));
        p.write(resource, &"c".repeat(6_000));
        assert!(cmake(&["--build", "build-cmake"]).contains("Generating"));
    }
}

#[test]
fn discovers_conan_metadata_for_the_selected_profile() {
    let p = Project::new("conan-pc");
    p.remove("src/bin/hello.cpp");
    p.write(
        "src/bin/probe.cpp",
        "#include <easypp_probe.h>\nint main() { return probe() == 42 ? 0 : 1; }\n",
    );
    let prefix = p.dir.join("dependency with spaces");
    p.write(
        "dependency with spaces/include/easypp_probe.h",
        "extern \"C\" int probe(void);\n",
    );
    p.write(
        "dependency with spaces/probe.c",
        "int probe(void) { return 42; }\n",
    );
    assert!(
        Command::new("clang")
            .args(["-shared", "-fPIC", "probe.c", "-o", "libeasypp_probe.so"])
            .current_dir(&prefix)
            .status()
            .unwrap()
            .success()
    );
    let pc = "build/conan/release/easypp-probe.pc";
    let metadata = format!(
        "prefix={}\nName: easypp-probe\nDescription: Conan metadata fixture\nVersion: 1\nCflags: -I\"${{prefix}}/include\"\nLibs: -L\"${{prefix}}\" -leasypp_probe\n",
        prefix.display()
    );
    // Another component can expose the same include directory.
    p.write(
        "build/conan/release/another-component.pc",
        &metadata.replace("-leasypp_probe", "-lwrong_component"),
    );
    p.write(pc, &metadata);
    assert!(
        p.ok(&["info", "--release"])
            .contains("easypp-probe (Conan)")
    );
    p.ok(&["run", "probe", "--release"]);
    assert!(!p.ok(&["info"]).contains("easypp-probe (Conan)"));
    p.write(
        pc,
        &metadata.replace("-leasypp_probe", "-lmissing_easypp_probe"),
    );
    assert!(
        p.fails(&["build", "--release"])
            .contains("missing_easypp_probe")
    );
}

#[test]
fn rejects_conan_1_before_resolving_dependencies() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::new("conan-1");
    p.write("conanfile.txt", "[requires]\nfixture/1\n");
    p.write(
        "tools/conan",
        r#"#!/bin/sh
if [ "$1" = --version ]; then
    printf 'Conan version 1.66.0\n'
    exit 0
fi
: >conan-was-used
exit 1
"#,
    );
    fs::set_permissions(p.dir.join("tools/conan"), fs::Permissions::from_mode(0o755)).unwrap();
    let original_path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools")).chain(std::env::split_paths(&original_path)),
    )
    .unwrap();
    let out = Command::new(easypp())
        .args(["deps", "install"])
        .current_dir(&p.dir)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(!p.exists("conan-was-used"));
    let diagnostic = text(&out);
    assert!(diagnostic.contains("Conan 2 is required"), "{diagnostic}");
    assert!(diagnostic.contains("Conan version 1.66.0"), "{diagnostic}");
}

#[test]
fn bootstraps_and_validates_conan_from_an_absolute_binary_directory() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let p = Project::new("conan-bootstrap");
    p.write("conanfile.txt", "[requires]\nfixture/1\n");
    p.write(
        "tools/pipx",
        r#"#!/bin/sh
set -eu
[ "$PWD" = / ]
case "$1" in
    environment) printf '%s\n' "$PIPX_BIN_DIR" ;;
    install)
        [ "$2" = 'conan>=2,<3' ]
        /bin/cp "$CONAN_FIXTURE" "$PIPX_BIN_DIR/conan"
        ;;
    *) exit 1 ;;
esac
"#,
    );
    p.write(
        "conan-fixture",
        r#"#!/bin/sh
set -eu
case "$1" in
    --version) printf 'Conan version 2.0.0\n' ;;
    profile) exit 0 ;;
    install)
        while [ "$1" != --output-folder ]; do shift; done
        /bin/mkdir -p "$2"
        printf 'Name: fixture\nDescription: test\nVersion: 1\n' >"$2/fixture.pc"
        ;;
    *) exit 1 ;;
esac
"#,
    );
    for script in ["tools/pipx", "conan-fixture"] {
        fs::set_permissions(p.dir.join(script), fs::Permissions::from_mode(0o755)).unwrap();
    }
    symlink("/bin/true", p.dir.join("tools/pkg-config")).unwrap();
    let bin = p.dir.join("pipx-bin");
    fs::create_dir(&bin).unwrap();
    let install = |path: &Path| {
        Command::new(easypp())
            .args(["deps", "install"])
            .current_dir(&p.dir)
            .env("PATH", p.dir.join("tools"))
            .env("PIPX_BIN_DIR", path)
            .env("CONAN_FIXTURE", p.dir.join("conan-fixture"))
            .output()
            .unwrap()
    };
    let relative = install(Path::new("pipx-bin"));
    assert!(!relative.status.success());
    assert!(text(&relative).contains("did not report an absolute executable directory"));
    assert!(!p.exists("pipx-bin/conan"));

    let absolute = install(&bin);
    assert!(absolute.status.success(), "{}", text(&absolute));
    assert!(p.exists("pipx-bin/conan") && p.exists("build/conan/debug/fixture.pc"));
}

#[test]
fn build_installs_missing_and_changed_conan_dependencies() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::new("conan-auto-install");
    p.write("conanfile.txt", "[requires]\nfixture/1\n");
    // Stand in for Conan to check install calls without a remote or global profile.
    p.write(
        "tools/conan",
        r#"#!/bin/sh
set -eu
if [ "$1" = --version ]; then printf 'Conan version 2.0.0\n'; exit 0; fi
if [ "$1" = profile ]; then exit 0; fi
[ "$1" = install ]
case "$2" in */.install/conanfile.txt) ;; *) exit 1 ;; esac
recipe=$2
shift 2
while [ "$#" -gt 0 ]; do
    case "$1" in
        --lockfile)
            case "$2" in */.install/conan.lock) ;; *) exit 1 ;; esac
            cmp conan.lock "$2"
            lock_seen=1
            shift ;;
        --lockfile=) [ ! -e conan.lock ]; lock_seen=1 ;;
        --output-folder) output=$2; shift ;;
    esac
    shift
done
[ "$lock_seen" = 1 ]
if [ -f slow-install ]; then
    printf 'Conan fixture is building\n'
    sleep 11
fi
if [ -f edit-manifest ]; then
    printf '[requires]\nfixture/4\n' >conanfile.txt
    [ "$(cat "$recipe")" = "$(printf '[requires]\nfixture/3')" ]
fi
mkdir -p "$output"
printf 'Name: fixture\nDescription: test\nVersion: 1\n' >"$output/fixture.pc"
printf 'install\n' >>conan-calls
"#,
    );
    let conan = p.dir.join("tools/conan");
    fs::set_permissions(conan, fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let build = || {
        let out = Command::new(easypp())
            .args(["build", "--release"])
            .current_dir(&p.dir)
            .env("PATH", &path)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        out
    };
    let calls = || {
        fs::read_to_string(p.dir.join("conan-calls"))
            .unwrap()
            .lines()
            .count()
    };
    p.write("slow-install", "");
    let first = build();
    assert!(String::from_utf8_lossy(&first.stdout).contains("Conan fixture is building"));
    let diagnostics = text(&first);
    assert!(
        diagnostics.contains("Conan: still waiting for dependency installation for release"),
        "{diagnostics}"
    );
    p.remove("slow-install");
    assert_eq!(calls(), 1);
    let cached = build();
    assert!(!text(&cached).contains("Conan: still waiting"));
    assert_eq!(calls(), 1);
    p.write("conanfile.txt", "[requires]\nfixture/2\n");
    build();
    assert_eq!(calls(), 2);

    p.write("conan.lock", "first revision");
    p.write(
        "build/conan/.install/packages/incomplete.pc",
        "partial install",
    );
    build();
    assert_eq!(calls(), 3);
    build();
    assert_eq!(calls(), 3);
    p.write("conan.lock", "second revision");
    build();
    assert_eq!(calls(), 4);
    p.remove("conan.lock");
    build();
    assert_eq!(calls(), 5);

    p.write("edit-manifest", "");
    let add = Command::new(easypp())
        .args(["deps", "add", "fixture/3", "--release"])
        .current_dir(&p.dir)
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(!add.status.success());
    assert!(
        text(&add).contains("changed during installation"),
        "{}",
        text(&add)
    );
    assert_eq!(
        fs::read_to_string(p.dir.join("conanfile.txt")).unwrap(),
        "[requires]\nfixture/4\n"
    );
    assert_eq!(
        fs::read_to_string(p.dir.join("build/conan/release/conanfile.txt")).unwrap(),
        "[requires]\nfixture/2\n"
    );
}

#[test]
fn named_modules_link_and_rebuild_importers() {
    let p = Project::new("cpp-modules");
    p.remove("src");
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/modules/src");
    assert!(
        Command::new("cp")
            .arg("-R")
            .arg(example)
            .arg(&p.dir)
            .status()
            .unwrap()
            .success()
    );
    let first = p.ok(&["run", "--release", "-j4"]);
    assert!(first.lines().any(|line| line == "35"), "{first}");
    assert!(!p.ok(&["build", "--release"]).contains("Compiling"));

    let interface = "src/libs/arithmetic/operations.cppm";
    p.write(
        interface,
        "export module arithmetic:operations;\nexport int double_value(int n) { return 3*n; }\n",
    );
    let updated = p.ok(&["run", "--release", "-j4"]);
    assert!(updated.lines().any(|line| line == "49"), "{updated}");
    assert!(updated.contains("Compiling src/bin/demo.cpp"), "{updated}");

    let bmi = "build/release/obj/libs/arithmetic/operations.cppm.o.pcm";
    p.remove(bmi);
    p.ok(&["build", "--release"]);
    assert!(p.exists(bmi));

    p.write(
        interface,
        "export module arithmetic:operations;\nimport report;\n",
    );
    assert!(
        p.fails(&["build", "--release"])
            .contains("module import cycle")
    );
}

#[test]
fn header_units_rebuild_and_share_with_named_modules() {
    let p = Project::new("header-units");
    p.remove("src");
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/header-units/src");
    assert!(
        Command::new("cp")
            .arg("-R")
            .arg(example)
            .arg(&p.dir)
            .status()
            .unwrap()
            .success()
    );
    p.write(
        "src/libs/scale/arrays.cppm",
        "export module arrays;\nexport import <array>;\n",
    );
    let source = "src/bin/demo/main.cpp";
    let main = fs::read_to_string(p.dir.join(source))
        .unwrap()
        .replace("import <array>;", "import \"array\";");
    p.write(source, &format!("import arrays;\n{main}"));
    let header = "src/bin/demo/input.hpp";
    p.write(header, "inline constexpr int input = 21;\n");
    p.write("src/bin/demo/constants.hpp", "#include \"input.hpp\"\n");

    let first = p.ok(&["run", "--release", "-j4"]);
    assert_eq!(first.matches("Precompiling header unit array").count(), 1);
    assert!(!p.ok(&["build", "--release"]).contains("Precompiling"));

    p.write(header, "inline constexpr int input = 20 + 1;\n");
    let updated = p.ok(&["run", "--release", "-j4"]);
    assert!(updated.contains("Precompiling header unit constants.hpp"));
    assert!(updated.contains("Compiling src/bin/demo/main.cpp"));
    assert!(!updated.contains("Precompiling header unit array"));

    assert!(p.fails(&["export-cmake"]).contains("header units"));
}

#[test]
#[ignore = "requires a Clang-compatible standard library module manifest"]
fn standard_library_modules_build_on_demand() {
    let p = Project::new("std-module");
    p.remove("src");
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/std-module/src");
    assert!(
        Command::new("cp")
            .arg("-R")
            .arg(example)
            .arg(&p.dir)
            .status()
            .unwrap()
            .success()
    );

    let demo = p.ok(&["run", "--release", "-j4"]);
    assert!(demo.lines().any(|line| line == "42"), "{demo}");
    let outputs = || {
        fs::read_dir(p.dir.join("build/release/obj/standard-modules"))
            .unwrap()
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "pcm"))
            .count()
    };
    assert_eq!(outputs(), 1);
    assert!(p.ok(&["test", "--release", "-j4"]).contains("1 passed"));
    assert_eq!(outputs(), 2);
    assert!(!p.ok(&["build", "--release"]).contains("Compiling"));
}

#[test]
#[ignore = "requires clang-scan-deps"]
fn module_scanner_follows_headers_and_compiler_changes_rebuild_modules() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::new("module-scanner");
    p.remove("src/bin/hello.cpp");
    p.write(
        "src/libs/math/math.cppm",
        "export module math;\nexport int answer() { return 42; }\n",
    );
    p.write(
        "src/bin/imports.hpp",
        "#ifdef NDEBUG\nimport math;\n#else\nimport debug_only;\n#endif\n",
    );
    p.write(
        "src/bin/check.cpp",
        "#include \"imports.hpp\"\nint main() { return answer() != 42; }\n",
    );
    p.ok(&["run", "--release"]);
    assert!(!p.ok(&["build", "--release"]).contains("Compiling"));
    assert!(p.fails(&["build"]).contains("debug_only"));

    let old = fs::read_to_string(p.dir.join("build/release/module-compiler")).unwrap();
    let compiler = Command::new("sh")
        .args(["-c", "command -v clang++"])
        .output()
        .unwrap();
    assert!(compiler.status.success());
    let compiler = std::str::from_utf8(&compiler.stdout).unwrap().trim();
    p.write(
        "tools/clang++",
        &format!("#!/bin/sh\nexec '{compiler}' \"$@\"\n"),
    );
    fs::set_permissions(
        p.dir.join("tools/clang++"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let original_path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools")).chain(std::env::split_paths(&original_path)),
    )
    .unwrap();
    let out = Command::new(easypp())
        .args(["build", "--release"])
        .current_dir(&p.dir)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("Compiling src/libs/math/math.cppm"));
    assert!(text(&out).contains("Compiling src/bin/check.cpp"));
    assert_ne!(
        fs::read_to_string(p.dir.join("build/release/module-compiler")).unwrap(),
        old
    );
}
