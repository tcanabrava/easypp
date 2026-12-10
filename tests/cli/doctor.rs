use super::support::*;

#[test]
fn doctor_checks_the_toolchain_inside_and_outside_projects() {
    let standalone = Project::temporary("doctor-standalone");
    fs::create_dir(&standalone.dir).unwrap();
    assert!(standalone.ok(&["doctor"]).contains("local toolchain"));
    assert!(!standalone.exists("build"));

    let project = Project::new("doctor");
    project
        .write("src/bin/config.h", "#define VALUE 42\n")
        .write(
            "src/bin/hello.cpp",
            "#define CONFIG_HEADER \"config.h\"\n#include CONFIG_HEADER\n\
             int main() { return VALUE != 42; }\n",
        );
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
