use super::support::*;

#[test]
fn fresh_checkouts_reuse_host_discovery_with_the_same_toolchain() {
    use std::os::unix::fs::PermissionsExt;

    let Some(compiler) = easypp_core::process::executable_in_path("clang") else {
        return;
    };
    let shared = Project::temporary("shared-toolchain-host");
    shared.write(
        "clang",
        "#!/bin/sh\nprintf 'probe\\n' >> \"$HOST_PROBES\"\nexec \"$REAL_CLANG\" \"$@\"\n",
    );
    shared.write(
        "pc/fixture.pc",
        "Name: fixture\nDescription: fixture\nVersion: 1\n",
    );
    fs::set_permissions(shared.dir.join("clang"), fs::Permissions::from_mode(0o755)).unwrap();
    let log = shared.dir.join("probe.log");
    let run = |project: &Project, args: &[&str]| {
        let out = shared
            .cached_toolchain()
            .current_dir(&project.dir)
            .env("REAL_CLANG", &compiler)
            .env("HOST_PROBES", &log)
            .args(["info", "--release"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
    };
    let one = Project::temporary("shared-toolchain-first");
    let two = Project::temporary("shared-toolchain-second");
    one.write("src/bin/main.c", "int main(void) {}\n");
    two.write("src/bin/main.c", "int main(void) {}\n");
    run(&one, &[]);
    let first = fs::read_to_string(&log).unwrap();
    assert!(!first.is_empty());
    run(&two, &[]);
    assert_eq!(fs::read_to_string(&log).unwrap(), first);
    shared.write(
        "pc/fixture.pc",
        "Name: fixture\nDescription: fixture\nVersion: 2.0\n",
    );
    let three = Project::temporary("shared-toolchain-invalidated");
    three.write("src/bin/main.c", "int main(void) {}\n");
    run(&three, &[]);
    let invalidated = fs::read_to_string(&log).unwrap();
    assert!(invalidated.len() > first.len());
    run(&two, &["--no-cache"]);
    assert!(fs::read_to_string(&log).unwrap().len() > invalidated.len());
}

#[test]
fn the_toolchain_cache_can_be_inspected_and_cleaned_outside_a_project() {
    let p = Project::new("toolchain-cache");
    let run = |args: &[&str]| {
        let out = p
            .cached_toolchain()
            .env("CC", "clang")
            .env_remove("EASYPP_CACHE_DIR")
            .env("XDG_CACHE_HOME", p.dir.join("user"))
            .current_dir(if args[0] == "cache" {
                p.dir.parent().unwrap()
            } else {
                &p.dir
            })
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        text(&out)
    };
    let cache = p.dir.join("user/easypp/toolchains");
    let empty = run(&["cache"]);
    assert!(empty.contains("Records  0"), "{empty}");
    assert!(!cache.exists());

    run(&["info"]);
    let notes = cache.join("notes.txt");
    fs::write(&notes, "mine").unwrap();
    let shown = run(&["cache"]);
    assert!(
        shown.contains(cache.to_str().unwrap()) && shown.contains("Records  1"),
        "{shown}"
    );
    let cleaned = run(&["cache", "clean"]);
    assert!(cleaned.contains("1 cached toolchains"), "{cleaned}");
    assert!(run(&["cache"]).contains("Records  0"));
    assert!(notes.exists());

    // An environment file can move the cache, so the command has to read it.
    p.write(
        ".env",
        &format!("EASYPP_CACHE_DIR={}\n", p.dir.join("moved").display()),
    );
    run(&["info"]);
    assert!(p.exists("moved/toolchains"));
    assert!(p.ok(&["cache"]).contains("moved/toolchains"));
    p.write(
        "explicit.env",
        &format!("EASYPP_CACHE_DIR={}\n", p.dir.join("explicit").display()),
    );
    assert!(
        p.ok(&["cache", "--env", "explicit.env"])
            .contains("explicit/toolchains")
    );
    p.write("moved/toolchains/host-v1-1234567890abcdef.json", "keep");
    for args in [
        &["--release"][..],
        &["--target", "wasm32"],
        &["--linkage", "shared"],
        &["--environment", "local"],
    ] {
        let rejected = p.fails(&[&["cache", "clean"][..], args].concat());
        assert!(
            rejected.contains(&format!("{} does not apply", args[0])),
            "{rejected}"
        );
        assert!(p.exists("moved/toolchains/host-v1-1234567890abcdef.json"));
    }
    let help = p.ok(&["cache", "clean", "--help"]);
    assert!(
        help.contains("--env ") && !help.contains("--sysroot"),
        "{help}"
    );
}

#[test]
fn doctor_checks_the_toolchain_inside_and_outside_projects() {
    let standalone = Project::temporary("doctor-standalone");
    fs::create_dir(&standalone.dir).unwrap();
    assert!(
        standalone
            .ok(&["info", "--check"])
            .contains("local toolchain")
    );
    assert!(!standalone.exists("build"));

    let project = Project::new("doctor");
    project
        .write("src/bin/config.h", "#define VALUE 42\n")
        .write(
            "src/bin/hello.cpp",
            "#define CONFIG_HEADER \"config.h\"\n#include CONFIG_HEADER\n\
             int main() { return VALUE != 42; }\n",
        );
    let report = project.ok(&["info", "--check"]);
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
        .args(["info", "--explain"])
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
fn pins_an_exact_header_provider_across_cached_builds() {
    if !have("pkg-config") {
        return;
    }
    let project = Project::temporary("pinned-provider");
    project
        .write(
            "src/bin/check.cpp",
            "#include <choicefixture.h>\n#include <aaa_otherfixture.h>\n#include <cstdio>\nextern \"C\" int library_provider();\nint main() { if (library_provider() != PROVIDER) return 1; std::printf(\"provider %d\\n\", PROVIDER); }\n",
        )
        .write("sdk/choice-1.0/choicefixture.h", "#define PROVIDER 1\n")
        .write("sdk/choice-2.0/choicefixture.h", "#define PROVIDER 2\n")
        .write("sdk/choice-2.0/aaa_otherfixture.h", "");
    for (name, version) in [("z-choice", 1), ("a-choice", 2)] {
        let directory = format!("sdk/choice-{version}.0");
        project.write(
            &format!("{directory}/choice.c"),
            &format!("int library_provider(void) {{ return {version}; }}\n"),
        );
        let library = easypp_core::toolchain::host(easypp_core::source::Lang::C)
            .command()
            .current_dir(project.dir.join(&directory))
            .args(["-shared", "-fPIC", "choice.c", "-o", "libchoicefixture.so"])
            .output()
            .unwrap();
        assert!(library.status.success(), "{}", text(&library));
        project.write(
            &format!("pc/{name}.pc"),
            &format!("Name: {name}\nDescription: Provider fixture\nVersion: {version}\nroot=${{pcfiledir}}/../{directory}\nCflags: -I${{root}}\nLibs: -L${{root}} -Wl,-rpath,${{root}} -lchoicefixture\n"),
        );
    }
    let invoke = |args: &[&str], pin: &str| {
        Command::new(easypp())
            .current_dir(&project.dir)
            .env("PKG_CONFIG_LIBDIR", project.dir.join("pc"))
            .env_remove("PKG_CONFIG_PATH")
            .env("EASYPP_HEADER_PROVIDERS", pin)
            .args(args)
            .output()
            .unwrap()
    };
    let run = ["run", "--release"];
    let pin = r#"{"choicefixture.h":"z-choice"}"#;
    for (selection, expected) in [("", "provider 2"), (pin, "provider 1"), ("", "provider 2")] {
        let output = invoke(&run, selection);
        assert!(output.status.success(), "{}", text(&output));
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), expected);
    }
    let explanation = invoke(&["info", "--explain"], pin);
    let diagnostics = text(&explanation);
    assert!(explanation.status.success(), "{diagnostics}");
    assert!(
        diagnostics.contains("provider pinned by EASYPP_HEADER_PROVIDERS"),
        "{diagnostics}"
    );
    assert!(diagnostics.contains("Provider z-choice"), "{diagnostics}");
    assert!(
        diagnostics.contains("/sdk/choice-1.0/choicefixture.h"),
        "{diagnostics}"
    );
    let output = invoke(&["build", "--release", "--report"], pin);
    assert!(output.status.success(), "{}", text(&output));
    let frozen = [
        "build",
        "--release",
        "--frozen",
        "build/release/build-report.json",
    ];
    let output = invoke(&frozen, pin);
    assert!(output.status.success(), "{}", text(&output));
    let output = invoke(&frozen, "");
    assert!(!output.status.success(), "{}", text(&output));
    assert!(!text(&output).contains("Compiling"), "{}", text(&output));

    for (pin, message) in [
        (r#"{"choicefixture.h":"z_choice"}"#, "is unavailable"),
        (
            r#"{"aaa_otherfixture.h":"z-choice"}"#,
            "does not expose that header",
        ),
        ("not JSON", "must be a JSON object"),
    ] {
        let output = invoke(&run, pin);
        let diagnostics = text(&output);
        assert!(!output.status.success(), "{diagnostics}");
        assert!(diagnostics.contains(message), "{diagnostics}");
        assert!(!diagnostics.contains("Compiling"), "{diagnostics}");
    }
}

#[test]
fn pinned_provider_requires_usable_metadata_and_recovers_when_restored() {
    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("provider-requires");
    let base = "Name: support\nDescription: fixture\nVersion: 1\n";
    p.write("src/bin/main.c", "#include <fixture.h>\nint main(void) { return 0; }\n")
        .write("sdk/fixture.h", "")
        .write("pc/support.pc", base)
        .write("pc/fixture.pc", "Name: fixture\nDescription: fixture\nVersion: 1\nCflags: -I${pcfiledir}/../sdk\nRequires: support\n");
    let invoke = |args: &[&str]| {
        Command::new(easypp())
            .current_dir(&p.dir)
            .env("PKG_CONFIG_LIBDIR", p.dir.join("pc"))
            .env_remove("PKG_CONFIG_PATH")
            .env("EASYPP_HEADER_PROVIDERS", r#"{"fixture.h":"fixture"}"#)
            .args(args)
            .output()
            .unwrap()
    };
    let run = ["run", "--release"];
    let output = invoke(&run);
    assert!(output.status.success(), "{}", text(&output));
    p.remove("pc/support.pc");
    for args in [
        &run[..],
        &["run", "--release", "--no-cache"],
        &["info", "--explain"],
    ] {
        let output = invoke(args);
        let message = text(&output);
        assert!(!output.status.success(), "{message}");
        assert!(
            message.contains("pinned for <fixture.h>") && message.contains("support"),
            "{message}"
        );
        assert!(
            !message.contains("Compiling") && !message.contains("Running"),
            "{message}"
        );
    }
    p.write("pc/support.pc", base);
    let output = invoke(&run);
    assert!(output.status.success(), "{}", text(&output));
    p.remove("pc/fixture.pc");
    for args in [&run[..], &["run", "--release", "--no-cache"]] {
        let output = invoke(args);
        assert!(!output.status.success(), "{}", text(&output));
        assert!(
            text(&output).contains("by EASYPP_HEADER_PROVIDERS is unavailable"),
            "{}",
            text(&output)
        );
    }
}

#[test]
fn system_include_paths_select_the_same_provider_for_builds_and_explanations() {
    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("system-include-provider");
    p.write(
        "src/bin/main.c",
        "#include <sdk_fixture.h>\nint main(void) { return VALUE != 42; }\n",
    )
    .write("sdk/sdk_fixture.h", "#define VALUE 42\n")
    .write("include/sdk_fixture.h", "#error relative package directory leaked into the build\n")
    .write(
        "pc/owner.pc",
        "Name: owner\nDescription: fixture\nVersion: 1\nCflags: -isystem include -isystem ${pcfiledir}/../sdk\n",
    );
    for selection in ["", r#"{"sdk_fixture.h":"owner"}"#] {
        for args in [["run", "--release"], ["info", "--explain"]] {
            let output = Command::new(easypp())
                .current_dir(&p.dir)
                .env("PKG_CONFIG_LIBDIR", p.dir.join("pc"))
                .env_remove("PKG_CONFIG_PATH")
                .env("EASYPP_HEADER_PROVIDERS", selection)
                .args(args)
                .output()
                .unwrap();
            let message = text(&output);
            assert!(output.status.success(), "{message}");
            if args[0] == "info" {
                assert!(
                    message.contains("Provider owner") && message.contains("/sdk/sdk_fixture.h"),
                    "{message}"
                );
            }
        }
    }
}

#[test]
fn doctor_reports_missing_cuda_and_conan_without_installing_or_building() {
    let project = Project::new("doctor-missing");
    project.write("src/bin/kernel.cu", "int main() { return 0; }\n");
    project.write("conanfile.txt", "[requires]\nzlib/1.3.1\n");
    let tools = project.dir.join("empty-path");
    fs::create_dir(&tools).unwrap();
    let out = Command::new(easypp())
        .args(["info", "--check"])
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
fn check_accepts_an_archiver_without_a_version_option() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::temporary("archiver-check");
    p.write("src/bin/main.c", "int main(void) { return 0; }\n");
    let archiver = easypp_core::process::executable_in_path("llvm-ar")
        .or_else(|| easypp_core::process::executable_in_path("ar"))
        .unwrap();
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let check = |script: &str| {
        p.write("tools/llvm-ar", script);
        fs::set_permissions(
            p.dir.join("tools/llvm-ar"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        Command::new(easypp())
            .args(["info", "--check", "--release"])
            .current_dir(&p.dir)
            .env("ARCHIVER", &archiver)
            .env("PATH", &path)
            .output()
            .unwrap()
    };
    // Apple's ar prints its usage and fails.
    let apple = "#!/bin/sh\n[ \"$1\" != --version ] || { echo usage >&2; exit 1; }\nexec \"$ARCHIVER\" \"$@\"\n";
    let out = check(apple);
    assert!(out.status.success(), "{}", text(&out));
    for (script, expected) in [
        (
            "#!/bin/sh\necho broken archiver >&2\nexit 1\n",
            "broken archiver",
        ),
        ("#!/bin/sh\nexit 0\n", "produced no archive"),
    ] {
        let out = check(script);
        assert!(
            !out.status.success() && text(&out).contains(expected),
            "{}",
            text(&out)
        );
    }
}
