use super::*;
use std::os::unix::fs::PermissionsExt;

fn plugin(p: &Project, name: &str, body: &str) {
    let path = format!("tools/easypp-build-{name}");
    p.write(&path, body);
    fs::set_permissions(p.dir.join(path), fs::Permissions::from_mode(0o755)).unwrap();
}

fn failure(p: &Project, args: &[&str], expected: &str) {
    let out = invoke(p, args);
    assert!(
        !out.status.success() && text(&out).contains(expected),
        "expected {expected}: {}",
        text(&out)
    );
}

#[test]
fn cmake_builds_a_git_library_before_publishing_its_pin() {
    if !have("cmake") || !have("python3") || !have("pkg-config") || !have("git") {
        return;
    }
    let p = Project::temporary("cmake-plugin");
    plugin(
        &p,
        "cmake",
        include_str!("../../../plugins/easypp-build-cmake"),
    );
    let repo = p.dir.join("../repo");
    p.write(
        "../repo/CMakeLists.txt",
        r#"cmake_minimum_required(VERSION 3.16)
project(twice C)
configure_file(cmake/config.h.in config.h)
configure_file(cmake/twice.pc.in twice.pc @ONLY)
add_library(twice impl/twice.c)
set_target_properties(twice PROPERTIES VERSION 1.0 SOVERSION 1)
target_include_directories(twice PRIVATE "${CMAKE_CURRENT_BINARY_DIR}")
install(TARGETS twice DESTINATION lib)
install(FILES api/twice.h DESTINATION include)
install(FILES "${CMAKE_CURRENT_BINARY_DIR}/twice.pc" DESTINATION lib/pkgconfig)
"#,
    )
    .write("../repo/api/twice.h", "int twice(int x);\n")
    .write(
        "../repo/impl/twice.c",
        "#include \"config.h\"\nint twice(int x) { return x * FACTOR; }\n",
    )
    .write(
        "../repo/src/unused.c",
        "#error must not compile vendored sources\n",
    )
    .write("../repo/cmake/config.h.in", "#define FACTOR @MULTIPLIER@\n")
    .write(
        "../repo/cmake/twice.pc.in",
        r#"prefix=@CMAKE_INSTALL_PREFIX@
Name: twice
Version: 1
Description: Test library
Cflags: -I${prefix}/include
Libs: -L${prefix}/lib -ltwice
"#,
    )
    .write(
        "src/tests/check.c",
        "#include <twice.h>\nint main(void) { return twice(21) != 42; }\n",
    );
    let git = |args: &[&str]| git_in(&repo, args);
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "good"]);
    git(&["tag", "v1"]);
    let manifest = "[dependencies.twice]\ngit='../repo'\ntag='v1'\nbuild='cmake'\n[dependencies.twice.build_options]\nMULTIPLIER=2\n";
    p.write("easypp.conf", manifest);
    let staged = command(&p, &["deps", "install", "--release"])
        .env("DESTDIR", p.dir.join("application-stage"))
        .output()
        .unwrap();
    assert!(staged.status.success(), "{}", text(&staged));
    assert!(!p.exists("application-stage"));
    assert_ok(&p, &["test", "--release", "--no-provision"]);
    failure(
        &p,
        &["test", "--linkage", "shared", "--release", "--no-provision"],
        "easypp build --linkage shared --release",
    );
    assert_ok(
        &p,
        &["test", "--linkage", "shared", "--release", "--report"],
    );
    assert_ok(
        &p,
        &[
            "test",
            "--linkage",
            "shared",
            "--release",
            "--frozen",
            "build/shared/release/test-build-report.json",
        ],
    );
    // Losing the real file leaves dangling links installed by CMake.
    let deps = p.dir.join("build/shared/release/deps/twice");
    let library = fs::read_dir(deps)
        .unwrap()
        .map(|e| e.unwrap().path().join("lib/libtwice.so.1.0"))
        .find(|path| path.is_file())
        .unwrap();
    fs::remove_file(library).unwrap();
    failure(
        &p,
        &["test", "--linkage", "shared", "--release", "--no-provision"],
        "plugin installation missing or stale",
    );
    assert_ok(&p, &["test", "--linkage", "shared", "--release"]);
    assert_ok(&p, &["export-cmake", "--release"]);
    assert!(!p.exists("cmake/thirdparty/twice/CMakeLists.txt"));
    for args in [
        &["-S", ".", "-B", "export", "-DCMAKE_BUILD_TYPE=Release"][..],
        &["--build", "export"],
    ] {
        let output = Command::new("cmake")
            .args(args)
            .current_dir(&p.dir)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
    }
    p.write(
        "../repo/CMakeLists.txt",
        "message(FATAL_ERROR \"broken update\")\n",
    );
    git(&["commit", "-qam", "broken"]);
    git(&["tag", "v2"]);
    failure(
        &p,
        &[
            "deps",
            "add",
            "--git",
            "../repo",
            "--name",
            "twice",
            "--release",
        ],
        "broken update",
    );
    assert_eq!(
        fs::read_to_string(p.dir.join("easypp.conf")).unwrap(),
        manifest
    );
    assert_ok(&p, &["test", "--release", "--no-provision"]);
}

const CUSTOM: &str = r#"#!/usr/bin/env python3
from pathlib import Path
import json, sys
r = json.load(sys.stdin)
assert r['protocol'] == 1 and r['jobs'] > 0 and r['cc'] and r['cxx']
assert Path(r['build']).is_dir()
source = Path(r['source'])
(source / 'generated').write_text('private')
prefix = Path(r['prefix'])
with open('calls', 'a') as f:
    print(json.dumps(r), file=f)
name = r['name']
if name == 'alpha':
    assert (Path(r['prefixes'][0]) / 'include/zeta.h').exists()
inc = prefix / 'include'
inc.mkdir()
(inc / (name + '.h')).write_text('#define VALUE ' + (source / 'data/input').read_text())
pc = prefix / 'share/pkgconfig'
pc.mkdir(parents=True)
(pc / (name + '.pc')).write_text(f'Name: {name}\nVersion: 1\nDescription: fixture\nCflags: -I{inc}\n')
print(json.dumps({'protocol': 1, 'pkg_config': [name]}))
"#;

#[test]
fn custom_plugin_is_cached_by_source_options_profile_and_executable() {
    if !have("python3") || !have("pkg-config") {
        return;
    }
    let p = Project::temporary("local-plugin");
    plugin(&p, "company", CUSTOM);
    let manifest = "[dependencies]\nexample={path='../work',build='company',build_options={enabled=true,targets=['x','y']}}\n";
    p.write("easypp.conf", manifest)
        .write("../work/data/input", "42")
        .write("../work/easypp.conf", "[options]\nleaked=true\n")
        .write(
            "src/tests/check.c",
            "#include <example.h>\n#ifdef WITH_LEAKED\n#error leaked native option\n#endif\nint main(void) {return VALUE != 42;}\n",
        );
    let calls = || {
        fs::read_to_string(p.dir.join("calls"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    assert_ok(&p, &["test"]);
    let request = &calls()[0];
    assert_eq!(
        request["options"],
        serde_json::json!({"enabled":true, "targets":["x","y"]})
    );
    assert!(!p.exists("src/thirdparty/.easypp/example/generated"));
    assert_ok(&p, &["test"]);
    assert_ok(&p, &["info", "--check"]);
    assert_eq!(calls().len(), 1);
    fs::remove_file(Path::new(request["prefix"].as_str().unwrap()).join("include/example.h"))
        .unwrap();
    failure(
        &p,
        &["build", "--no-provision"],
        "plugin installation missing or stale",
    );
    assert_ok(&p, &["test"]);
    p.write("easypp.conf", &manifest.replace("true", "false"));
    failure(&p, &["info"], "plugin installation missing or stale");
    assert_eq!(calls().len(), 2);
    assert_ok(&p, &["test"]);
    plugin(&p, "company", &format!("{CUSTOM}\n# changed\n"));
    failure(
        &p,
        &["test", "--no-provision"],
        "plugin installation missing or stale",
    );
    assert_ok(&p, &["test"]);
    p.write("../work/data/input", "21 * 2");
    assert_ok(&p, &["test"]);
    assert_ok(&p, &["test", "--release"]);
    assert_eq!(calls().len(), 6);
    // Changing only an executable bit can enable an upstream configure step.
    fs::set_permissions(
        p.dir.join("../work/data/input"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    assert_ok(&p, &["test", "--release"]);
    assert_eq!(calls().len(), 7);
    let cached = p.dir.join("src/thirdparty/.easypp/example/data/input");
    assert_ne!(
        fs::metadata(cached).unwrap().permissions().mode() & 0o111,
        0
    );
}

#[test]
fn only_root_declarations_select_plugins_and_dependencies_build_first() {
    if !have("python3") {
        return;
    }
    let p = Project::temporary("plugin-order");
    p.write("src/bin/main.c", "int main(void) {return 0;}\n");
    plugin(&p, "company", CUSTOM);
    p.write("easypp.conf", "[dependencies]\nalpha={path='../alpha',build='company'}\nzeta={path='../zeta',build='company'}\n")
        .write("../alpha/data/input", "1")
        .write("../zeta/data/input", "2")
        .write("../alpha/easypp.conf", "[dependencies]\nzeta={path='../zeta',build='company'}\n");
    failure(&p, &["deps", "install"], "only the project easypp.conf");
    p.write(
        "../alpha/easypp.conf",
        "[dependencies]\nzeta={path='../zeta',with=['fast']}\n",
    );
    failure(
        &p,
        &["deps", "install"],
        "cannot use with for a build plugin",
    );
    assert!(!p.exists("calls"));
    p.write(
        "../alpha/easypp.conf",
        "[dependencies]\nzeta={path='../zeta'}\n",
    );
    assert_ok(&p, &["deps", "install"]);
}

#[test]
fn missing_invalid_or_failing_plugin_is_never_a_native_build() {
    let p = Project::temporary("bad-plugin");
    p.write("src/bin/main.c", "int main(void) {return 0;}\n");
    p.write("../work/lib.h", "").write(
        "easypp.conf",
        "[dependencies]\nlib={path='../work',build='../bad'}\n",
    );
    let install = ["deps", "install"];
    failure(&p, &install, "build must name a plugin");
    p.write(
        "easypp.conf",
        "[dependencies]\nlib={path='../work',build_options={a=1}}\n",
    );
    failure(&p, &install, "build_options requires");
    p.write(
        "easypp.conf",
        "[dependencies]\nlib={path='../work',build='fixture-invalid'}\n",
    );
    failure(&p, &install, "install easypp-build-fixture-invalid on PATH");
    for (script, message) in [
        ("exit 7", "plugin failed"),
        ("echo nonsense", "invalid plugin response"),
        (
            r#"echo '{"protocol":2,"pkg_config":["lib"]}'"#,
            "expected plugin protocol",
        ),
        (r#"echo '{"protocol":1,"pkg_config":["lib"]}'"#, "reported"),
        (
            r#"echo '{"protocol":1,"pkg_config":["../lib"]}'"#,
            "invalid pkg-config name",
        ),
    ] {
        plugin(&p, "fixture-invalid", &format!("#!/bin/sh\n{script}\n"));
        failure(&p, &install, message);
        assert!(!p.exists("src/thirdparty/.easypp/lib"));
    }
}

#[test]
fn invalid_plugin_metadata_cannot_publish_the_source() {
    if !have("python3") {
        return;
    }
    let p = Project::temporary("bad-plugin-metadata");
    p.write("src/bin/main.c", "int main(void) {return 0;}\n")
        .write(
            "easypp.conf",
            "[dependencies]\nexample={path='../work',build='company'}\n",
        )
        .write("../work/data/input", "1");
    plugin(&p, "company", &CUSTOM.replace("Version: 1", "Other: field"));
    failure(&p, &["deps", "install"], "missing Version");
    assert!(!p.exists("src/thirdparty/.easypp/example"));
    plugin(
        &p,
        "company",
        &format!("{CUSTOM}\n(prefix / 'outside').symlink_to(source / 'generated')\n"),
    );
    failure(&p, &["deps", "install"], "unsupported plugin output");
    assert!(!p.exists("src/thirdparty/.easypp/example"));
}

#[test]
fn static_plugin_links_private_libraries_and_survives_clean_frozen_rebuild() {
    if !have("cmake") || !have("python3") || !have("pkg-config") {
        return;
    }
    let p = plugin_with_private_library();
    assert_ok(&p, &["test", "--release", "--report"]);
    fs::copy(
        p.dir.join("build/release/test-build-report.json"),
        p.dir.join("expected.json"),
    )
    .unwrap();
    p.ok(&["clean"]);
    assert_ok(&p, &["deps", "install", "--release"]);
    let frozen = ["test", "--release", "--frozen", "expected.json"];
    assert_ok(&p, &frozen);

    let mut changed = read_json(p.dir.join("expected.json"));
    let flags = changed["tests"][0]["compile_flags"].as_array_mut().unwrap();
    let definition = flags
        .iter_mut()
        .find(|flag| {
            flag.as_str()
                .is_some_and(|s| s.starts_with("-DANSWER_ROOT="))
        })
        .unwrap();
    *definition = format!("{}-other", definition.as_str().unwrap()).into();
    p.write("changed.json", &changed.to_string());
    failure(
        &p,
        &["test", "--release", "--frozen", "changed.json"],
        "tests[0].compile_flags",
    );

    // An archive-only plugin has no runtime paths to relocate.
    p.write("tools/patchelf", "#!/bin/sh\nexit 91\n");
    fs::set_permissions(
        p.dir.join("tools/patchelf"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    assert_ok(
        &p,
        &[
            "install",
            "--release",
            "--prefix",
            p.dir.join("prefix").to_str().unwrap(),
        ],
    );

    // Reprovisioning with a different executable must still invalidate the report.
    plugin(
        &p,
        "cmake",
        &format!(
            "{}\n# changed\n",
            include_str!("../../../plugins/easypp-build-cmake")
        ),
    );
    assert_ok(&p, &["deps", "install", "--release"]);
    failure(&p, &frozen, "build_plugins.answer.sha256 differs");
}

fn plugin_with_private_library() -> Project {
    let p = Project::temporary("cmake-private");
    plugin(
        &p,
        "cmake",
        include_str!("../../../plugins/easypp-build-cmake"),
    );
    let program = "#include <answer.h>\nint main(void) { return answer() != 42; }\n";
    p.write("src/bin/demo.c", program)
        .write("src/tests/check.c", program)
        .write(
            "easypp.conf",
            "[dependencies]\nanswer = { path = '../vendor', build = 'cmake' }\n",
        )
        .write("../vendor/answer.h", "int answer(void);\n")
        .write(
            "../vendor/answer.c",
            "int helper(void); int answer(void){return helper();}\n",
        )
        .write("../vendor/helper.c", "int helper(void){return 42;}\n")
        .write(
            "../vendor/CMakeLists.txt",
            r#"cmake_minimum_required(VERSION 3.16)
project(answer C)
add_library(answer answer.c)
add_library(answer_helper helper.c)
target_link_libraries(answer PRIVATE answer_helper)
set_target_properties(answer answer_helper PROPERTIES VERSION 1.2.3 SOVERSION 1)
install(TARGETS answer DESTINATION lib)
if(PRIVATE_DIRECTORY)
    set_target_properties(answer PROPERTIES INSTALL_RPATH "$ORIGIN/private")
    install(TARGETS answer_helper DESTINATION lib/private)
else()
    install(TARGETS answer_helper DESTINATION lib)
endif()
install(FILES answer.h DESTINATION include)
configure_file(answer.pc.in answer.pc @ONLY)
install(FILES "${CMAKE_CURRENT_BINARY_DIR}/answer.pc" DESTINATION lib/pkgconfig)
"#,
        )
        .write(
            "../vendor/answer.pc.in",
            r#"prefix=${pcfiledir}/../..
Name: answer
Description: fixture
Version: 1
Cflags: -I${prefix}/include -DANSWER_ROOT=@CMAKE_INSTALL_PREFIX@
Libs: -L${prefix}/lib -lanswer
Libs.private: -lanswer_helper
"#,
        );
    p
}

#[cfg(target_os = "linux")]
#[test]
fn shared_plugin_install_moves_with_its_versioned_and_indirect_libraries() {
    if !have("cmake") || !have("python3") || !have("pkg-config") || !have("patchelf") {
        return;
    }
    for (private, direct) in [(false, false), (true, false), (true, true)] {
        let p = plugin_with_private_library();
        if private {
            p.write("easypp.conf", "[dependencies.answer]\npath='../vendor'\nbuild='cmake'\nbuild_options={PRIVATE_DIRECTORY=true}\n");
        }
        if direct {
            let pc = "../vendor/answer.pc.in";
            let template = fs::read_to_string(p.dir.join(pc)).unwrap();
            p.write(
                pc,
                &template.replace("-L${prefix}/lib -lanswer", "${prefix}/lib/libanswer.so"),
            );
        }
        verify_moved_install(&p);
    }
}

#[cfg(target_os = "linux")]
fn verify_moved_install(p: &Project) {
    let prefix = p.dir.join("installed");
    let moved = p.dir.join("moved");
    assert_ok(
        p,
        &[
            "install",
            "--release",
            "--linkage",
            "shared",
            "--prefix",
            prefix.to_str().unwrap(),
        ],
    );
    let rpath = |file: &Path| {
        let out = Command::new("patchelf")
            .arg("--print-rpath")
            .arg(file)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        String::from_utf8(out.stdout).unwrap()
    };
    let built = p.dir.join("build/shared/release/bin/demo");
    assert!(rpath(&built).contains("install-"));
    let out = Command::new(built)
        .env_remove("LD_LIBRARY_PATH")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(rpath(&prefix.join("bin/demo")).trim(), "$ORIGIN/../lib");
    assert_eq!(rpath(&prefix.join("lib/libanswer.so.1")).trim(), "$ORIGIN");
    assert!(prefix.join("lib/libanswer_helper.so.1").is_file());
    p.ok(&["clean"]);
    fs::rename(&prefix, &moved).unwrap();
    let out = Command::new(moved.join("bin/demo"))
        .env_remove("LD_LIBRARY_PATH")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    p.ok(&["uninstall", "--prefix", moved.to_str().unwrap()]);
    assert!(!moved.join("lib/libanswer_helper.so.1").exists());
}
