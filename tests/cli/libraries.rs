use super::support::*;

#[test]
fn nested_response_files_cannot_override_a_package_abi() {
    let p = Project::temporary("response-abi");
    p.write("src/bin/main.cpp", "#include <choicesdk/codec.h>\nint main() {}\n")
        .write("sdk/include/choicesdk/codec.h", "")
        .write(
            "sdk/pc/choicesdk.pc",
            "Name: choicesdk\nDescription: enum ABI\nVersion: 1\nCflags: -I${pcfiledir}/../include -fshort-enums\n",
        )
        .write("outer.rsp", "@\"inner flags.rsp\"\n");
    for (variable, value, origin) in [
        ("CXXFLAGS", "@outer.rsp", "environment"),
        ("CPPFLAGS", "@outer.rsp", "environment"),
        ("CXX", "clang++ @outer.rsp", "compiler arguments"),
    ] {
        let build = || {
            Command::new(easypp())
                .current_dir(&p.dir)
                .env("PKG_CONFIG_PATH", p.dir.join("sdk/pc"))
                .env("CXX", "clang++")
                .env_remove("CPPFLAGS")
                .env_remove("CXXFLAGS")
                .env(variable, value)
                .args(["build", "--release"])
                .output()
                .unwrap()
        };
        p.write("inner flags.rsp", "-fshort-enums\n");
        let matching = build();
        assert!(matching.status.success(), "{variable}: {}", text(&matching));
        p.write("inner flags.rsp", "-fno-short-enums\n");
        let conflict = build();
        let message = text(&conflict);
        assert!(!conflict.status.success(), "{variable}: {message}");
        for expected in [
            "incompatible ABI settings",
            "choicesdk",
            "-fshort-enums",
            "-fno-short-enums",
            origin,
        ] {
            assert!(message.contains(expected), "{variable}: {message}");
        }
        assert!(!message.contains("Compiling"), "{variable}: {message}");
    }
}

#[test]
fn configured_include_root_resolves_the_owning_library() {
    let p = Project::temporary("configured-include-root");
    p.write(".env", "CPPFLAGS=-I src/libs/port/include\n")
        .write(
            "src/libs/port/include/board/answer.h",
            "int answer(void);\n",
        )
        .write(
            "src/libs/port/answer.c",
            "#include <board/answer.h>\nint answer(void) { return 42; }\n",
        )
        .write(
            "src/bin/probe.c",
            "#include <board/answer.h>\nint main(void) { return answer() != 42; }\n",
        );
    p.ok(&["run", "--release"]);
    p.ok(&["clean"]);
    p.write(".env", "CPPFLAGS=@flags.rsp\n")
        .write("flags.rsp", "-I src/libs/port/include\n");
    p.ok(&["run", "--release"]);
}

#[test]
fn language_flags_select_different_libraries_through_one_header() {
    let p = Project::temporary("language-includes");
    p.write(".env", "CC=clang\nCXX=clang++\nCPPFLAGS=\nCFLAGS=@c.rsp\nCXXFLAGS=-Icpp\n")
        .write("c.rsp", "-I c\n")
        .write("src/bin/demo/shared.h", "#include <bridge.h>\n")
        .write("c/bridge.h", "#include <first/value.h>\n")
        .write("cpp/bridge.h", "#include <second/value.h>\n")
        .write("src/libs/first/value.h", "int first(void);\n")
        .write("src/libs/first/value.c", "int first(void) { return 1; }\n")
        .write("src/libs/second/value.h", "int second();\n")
        .write("src/libs/second/value.cpp", "int second() { return 2; }\n")
        .write("src/bin/demo/a.c", "#include \"shared.h\"\nint a(void) { return first(); }\n")
        .write("src/bin/demo/main.cpp", "#include \"shared.h\"\nextern \"C\" int a();\nint main() { return a() + second() != 3; }\n");
    p.ok(&["run", "--release"]);
    p.write(
        ".env",
        "CC='clang @c.rsp'\nCXX='clang++ -Icpp'\nCPPFLAGS=\nCFLAGS=\nCXXFLAGS=\n",
    );
    p.ok(&["run", "--release"]);
}

#[test]
fn driver_include_paths_precede_the_project_library_root() {
    let p = Project::temporary("driver-include-order");
    p.write(".env", "CC='clang -Ifirst'\n")
        .write("src/libs/fallback/choice.h", "#error wrong header\n")
        .write("first/fallback/choice.h", "#include <selected/value.h>\n")
        .write("src/libs/selected/value.h", "int selected(void);\n")
        .write(
            "src/libs/selected/value.c",
            "int selected(void) { return 42; }\n",
        )
        .write(
            "src/bin/demo.c",
            "#include <fallback/choice.h>\nint main(void) { return selected() != 42; }\n",
        );
    p.ok(&["run", "--release"]);
}

#[test]
fn shared_header_follows_each_sources_include_path() {
    let p = Project::temporary("source-include-paths");
    p.write(
        "easypp.conf",
        "[[compile]]\npath = 'src/bin/demo/a.c'\nflags = ['-Ileft']\n\
         [[compile]]\npath = 'src/bin/demo/b.c'\nflags = ['-Iright']\n",
    )
    .write("src/bin/demo/shared.h", "#include <bridge.h>\n")
    .write("left/bridge.h", "#include <one/value.h>\n")
    .write("right/bridge.h", "#include <two/value.h>\n")
    .write("src/libs/one/value.h", "int one(void);\n")
    .write("src/libs/one/value.c", "int one(void) { return 1; }\n")
    .write("src/libs/two/value.h", "int two(void);\n")
    .write("src/libs/two/value.c", "int two(void) { return 2; }\n")
    .write(
        "src/bin/demo/a.c",
        "#include \"shared.h\"\nint b(void);\nint main(void) { return one() + b() != 3; }\n",
    )
    .write(
        "src/bin/demo/b.c",
        "#include \"shared.h\"\nint b(void) { return two(); }\n",
    );
    p.ok(&["run", "--release"]);

    // Only the second search path now requires a compiler probe.
    p.write(
        "right/bridge.h",
        "#define VALUE_HEADER <two/value.h>\n#include VALUE_HEADER\n",
    );
    p.ok(&["run", "--release"]);
}

/// The compiler searches the folders of a compile rule first, so discovery must
/// not match their headers with an installed package that has the same names.
#[test]
fn compile_rule_include_folders_come_before_installed_packages() {
    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("rule-includes");
    p.write(
        "easypp.conf",
        "[[compile]]\npath = \"src\"\nflags = [\"-Isrc/libs/engine\", \"-I\", \"include\"]\n",
    )
    .write("src/libs/engine/input.h", "int input(void);\n")
    .write(
        "src/libs/engine/input.c",
        "#include \"input.h\"\n#include \"settings.h\"\nint input(void) { return SETTING; }\n",
    )
    .write("include/settings.h", "#define SETTING 42\n")
    .write(
        "src/bin/app.c",
        "#include \"input.h\"\n#include \"settings.h\"\nint main(void) { return input() != SETTING; }\n",
    );
    for name in ["input", "settings"] {
        p.write(&format!("sdk/include/{name}.h"), "#error wrong header\n")
            .write(
                &format!("sdk/pc/{name}.pc"),
                &format!(
                    "Name: {name}\nDescription: fixture\nVersion: 1\nCflags: -I{0}/include\n\
                     Libs: -L{0} -lunrelated{name}\n",
                    p.dir.join("sdk").display()
                ),
            );
    }
    for args in [&["run", "--release"][..], &["info"]] {
        let out = Command::new(easypp())
            .args(args)
            .current_dir(&p.dir)
            .env("PKG_CONFIG_PATH", p.dir.join("sdk/pc"))
            .output()
            .unwrap();
        let message = text(&out);
        assert!(out.status.success(), "{message}");
        assert!(!message.contains("settings"), "{message}");
    }
}

#[test]
fn targeted_static_commands_build_only_reachable_libraries() {
    let project = Project::temporary("targeted-libraries");
    project
        .write(
            "src/bin/demo.cpp",
            "#include <used/api.h>\nint main() { return result() != 42; }\n",
        )
        .write("src/libs/used/api.h", "int result();\n")
        .write(
            "src/libs/used/api.cpp",
            "#include <leaf/value.h>\nint result() { return value(); }\n",
        )
        .write("src/libs/leaf/value.h", "int value();\n")
        .write("src/libs/leaf/value.cpp", "int value() { return 42; }\n")
        .write(
            "src/libs/unrelated/other.cpp",
            "int other() { return 100; }\n",
        );
    let output = project.ok(&["run", "--release", "demo"]);
    assert!(
        output.contains("Compiling src/libs/leaf/value.cpp"),
        "{output}"
    );
    assert!(!output.contains("Compiling src/libs/unrelated"), "{output}");

    let all = project.ok(&["build", "--release", "--libs"]);
    assert!(
        all.contains("Compiling src/libs/unrelated/other.cpp"),
        "{all}"
    );
    project.ok(&["run", "--release", "demo"]);
    assert!(project.exists("build/release/lib/libunrelated.a"));
}

#[test]
fn shared_library_export_definition_is_private_and_available_during_discovery() {
    let p = Project::temporary("shared-export-symbol");
    p.write("src/libs/4codec-core/codec.h", "int codec_value(void);\n")
        .write(
            "src/libs/4codec-core/codec.c",
            r#"#include "codec.h"
#ifdef _4codec_core_EXPORTS
#define BACKEND_HEADER "backend/backend.h"
#include BACKEND_HEADER
int codec_value(void) { return backend_value(); }
#else
int codec_value(void) { return 17; }
#endif
"#,
        )
        .write("src/libs/backend/backend.h", "int backend_value(void);\n")
        .write(
            "src/libs/backend/backend.c",
            "int backend_value(void) { return 42; }\n",
        )
        .write("src/libs/client/client.h", "int client_value(void);\n")
        .write(
            "src/libs/client/client.c",
            r#"#include "client.h"
#include "4codec-core/codec.h"
#ifdef _4codec_core_EXPORTS
#error codec export definition leaked into a dependent library
#endif
int client_value(void) { return codec_value(); }
"#,
        )
        .write(
            "src/bin/4codec-core.c",
            r#"#include "client/client.h"
#include <stdio.h>
#if defined(_4codec_core_EXPORTS) || defined(client_EXPORTS)
#error a library export definition leaked into an executable
#endif
int main(void) { printf("%d\n", client_value()); }
"#,
        );

    for (linkage, expected) in [("shared", "42"), ("static", "17")] {
        let out = p.ok(&["run", "--release", "--linkage", linkage]);
        assert!(out.lines().any(|line| line == expected), "{out}");
        let db = read_json(p.dir.join("compile_commands.json"));
        for entry in db.as_array().unwrap() {
            let file = entry["file"].as_str().unwrap();
            let pic = entry["arguments"]
                .as_array()
                .unwrap()
                .iter()
                .any(|flag| flag == "-fPIC");
            assert_eq!(
                pic,
                linkage == "shared" && file.starts_with("src/libs/"),
                "{entry}"
            );
        }
    }
    p.ok(&["export-cmake", "--linkage", "shared"]);
    let cmake = fs::read_to_string(p.dir.join("src/libs/4codec-core/CMakeLists.txt")).unwrap();
    assert!(
        cmake.contains(
            "set_property(TARGET 4codec-core_lib PROPERTY DEFINE_SYMBOL _4codec_core_EXPORTS)"
        ),
        "{cmake}"
    );
}

#[test]
fn refreshed_pkg_config_flags_reach_cached_macro_probes() {
    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("pkg-flags");
    p.write("sdk/localfixture/config.h", "")
        .write(
            "src/bin/main.c",
            "#include <localfixture/config.h>\n#define IO <stdio.h>\n#include IO\nint main(void) { printf(\"%d\\n\", VALUE); }\n",
        );
    let run = || {
        let out = Command::new(easypp())
            .args(["run", "--release"])
            .current_dir(&p.dir)
            .env("PKG_CONFIG_LIBDIR", p.dir.join("pc"))
            .env_remove("PKG_CONFIG_PATH")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    for value in [11, 42] {
        // Overwrite the file without adding or removing directory entries.
        p.write("pc/localfixture.pc", &format!(
            "Name: localfixture\nDescription: fixture\nVersion: 1\nCflags: -I{}/sdk -DVALUE={value}\nLibs: -lm\n", p.dir.display()
        ));
        let rebuilt = run();
        assert!(
            rebuilt.lines().any(|line| line == value.to_string()),
            "{rebuilt}"
        );
        assert!(!run().contains("Compiling"));
    }
}

#[test]
fn links_used_components_of_a_split_pkg_config_library() {
    if !have("pkg-config") || !have("readelf") {
        return;
    }
    let p = Project::temporary("split-pkg-config");
    p.write("sdk/include/splitcodec/codec.h", "int codec_value(void);\n")
        .write("sdk/include/splitcodec/decoder.h", "int decode(void);\n")
        .write("src/libs/example/example.h", "int example(void);\n")
        .write("src/libs/example/example.c", "#include <splitcodec/codec.h>\n#include <splitcodec/decoder.h>\n#include \"example.h\"\nint example(void) { return decode() + codec_value(); }\n")
        .write("src/tests/client.c", "#include \"example/example.h\"\nint main(void) { return example() != 42; }\n");

    for (name, source, requires) in [
        ("splitcodec", "int codec_value(void) { return 1; }", ""),
        (
            "splitcodec-decode",
            "int decode(void) { return 41; }",
            "splitcodec",
        ),
        (
            "splitcodec-encode",
            "int encode(void) { return 0; }",
            "splitcodec",
        ),
        ("splitcodec-unrelated", "int decode(void) { return 0; }", ""),
        ("splitcodec-missing", "", "splitcodec"),
    ] {
        p.write(
            &format!("sdk/pc/{name}.pc"),
            &format!("Name: {name}\nDescription: fixture\nVersion: 1\nRequires: {requires}\nCflags: -I${{pcfiledir}}/../include\nLibs: -L${{pcfiledir}}/.. -l{name}\n"),
        );
        if source.is_empty() {
            continue;
        }
        p.write("sdk/fixture.c", source);
        let out = Command::new("clang")
            .current_dir(&p.dir)
            .args(["-shared", "-fPIC", "sdk/fixture.c", "-o"])
            .arg(format!("sdk/lib{name}.so"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
    }

    for (linkage, artifact) in [
        ("static", "build/release/tests/client"),
        ("shared", "build/shared/release/lib/libexample.so"),
    ] {
        let out = Command::new(easypp())
            .args(["test", "--release", "--linkage", linkage])
            .current_dir(&p.dir)
            .env("PKG_CONFIG_PATH", p.dir.join("sdk/pc"))
            .env("LD_LIBRARY_PATH", p.dir.join("sdk"))
            .env_remove("LMOD_CMD")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        let out = Command::new("readelf")
            .arg("-d")
            .arg(p.dir.join(artifact))
            .output()
            .unwrap();
        let dependencies = text(&out);
        assert!(out.status.success(), "{dependencies}");
        assert!(
            dependencies.contains("libsplitcodec-decode.so"),
            "{dependencies}"
        );
        assert!(
            !dependencies.contains("libsplitcodec-encode.so"),
            "{dependencies}"
        );
        assert!(
            !dependencies.contains("libsplitcodec-unrelated.so"),
            "{dependencies}"
        );
    }
}

#[test]
fn angled_includes_do_not_resolve_to_an_adjacent_header() {
    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("angled-header");
    p.write(
        "src/bin/main.c",
        "#include <easypp_angle_fixture.h>\nint main(void) { return VALUE != 42; }\n",
    );
    p.write("src/bin/easypp_angle_fixture.h", "#define VALUE 0\n");
    p.write(
        "fixture/include/easypp_angle_fixture.h",
        "#define VALUE 42\n",
    );
    p.write(
        "fixture/pc/angle.pc",
        "Name: angle\nDescription: fixture\nVersion: 1\nCflags: -I${pcfiledir}/../include\n",
    );
    for _ in 0..2 {
        let output = Command::new(easypp())
            .args(["run", "--release"])
            .current_dir(&p.dir)
            .env("PKG_CONFIG_PATH", p.dir.join("fixture/pc"))
            .env_remove("LMOD_CMD")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
    }
}

#[test]
fn rejects_an_installed_library_whose_linker_name_matches_the_checkout() {
    if !have("pkg-config") || !have("ar") {
        return;
    }
    let p = Project::temporary("installed-library-shadowing");
    let test_source = "src/tests/client.c";
    p.write("src/libs/shadowcodec/shadowcodec.h", "int codec_value(void);\n")
        .write("src/libs/shadowcodec/codec.c", "int codec_value(void) { return 42; }\n")
        .write("sdk/include/shadowcodec.h", "#define SDK_VALUE 17\n")
        .write("sdk/bridge/bridge.h", "#define SDK_VALUE 17\n")
        .write(
            "sdk/pc/vendor-codec-sdk.pc",
            "Name: Vendor Codec SDK\nDescription: fixture\nVersion: 1\nCflags: -I${pcfiledir}/../include\nLibs: -L${pcfiledir}/.. -lshadowcodec\n",
        )
        .write(
            "sdk/pc/bridge.pc",
            "Name: Bridge\nDescription: fixture\nVersion: 1\nCflags: -I${pcfiledir}/../bridge\nRequires: vendor-codec-sdk\n",
        )
        .write(test_source, "#include <shadowcodec.h>\nint main(void) { return SDK_VALUE != 17; }\n");
    let archive = Command::new("ar")
        .arg("rcs")
        .arg(p.dir.join("sdk/libshadowcodec.a"))
        .output()
        .unwrap();
    assert!(archive.status.success(), "{}", text(&archive));

    let test = |pin: Option<&str>| {
        let mut command = Command::new(easypp());
        command
            .args(["test", "--release"])
            .current_dir(&p.dir)
            .env("PKG_CONFIG_PATH", p.dir.join("sdk/pc"))
            .env_remove("LMOD_CMD");
        match pin {
            Some(pin) => command.env("EASYPP_HEADER_PROVIDERS", pin),
            None => command.env_remove("EASYPP_HEADER_PROVIDERS"),
        };
        command.output().unwrap()
    };
    let out = test(None);
    let diagnostics = text(&out);
    assert!(!out.status.success(), "{diagnostics}");
    assert!(diagnostics.contains("provider vendor-codec-sdk links an installed library with the same name as 'shadowcodec'"), "{diagnostics}");
    assert!(
        diagnostics.contains("Use a header from src/libs/shadowcodec"),
        "{diagnostics}"
    );

    let out = test(Some(r#"{"shadowcodec.h":"vendor-codec-sdk"}"#));
    assert!(out.status.success(), "{}", text(&out));

    p.write(
        test_source,
        "#include <bridge.h>\nint main(void) { return SDK_VALUE != 17; }\n",
    );
    let out = test(None);
    assert!(out.status.success(), "{}", text(&out));

    p.write(
        test_source,
        "#include <shadowcodec/shadowcodec.h>\nint main(void) { return codec_value() != 42; }\n",
    );
    let out = test(None);
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn rejects_an_inferred_archive_with_the_same_name_as_the_checkout() {
    if !have("gcc") || !have("g++") {
        return;
    }
    let p = Project::temporary("archive-shadowing");
    p.write(
        "src/libs/barecodec/local.c",
        "int codec_value(void) { return 42; }\n",
    )
    .write("sdk/include/barecodec.h", "")
    .write("sdk/lib/libbarecodec.a", "")
    .write(
        "src/bin/client.c",
        "#include <barecodec.h>\nint main(void) { return 0; }\n",
    );
    let out = Command::new(easypp())
        .args(["build", "--release"])
        .current_dir(&p.dir)
        .env("CC", "gcc")
        .env("CXX", "g++")
        .env("C_INCLUDE_PATH", p.dir.join("sdk/include"))
        .env("LIBRARY_PATH", p.dir.join("sdk/lib"))
        .env_remove("EASYPP_HEADER_PROVIDERS")
        .output()
        .unwrap();
    let diagnostics = text(&out);
    assert!(!out.status.success(), "{diagnostics}");
    assert!(
        diagnostics.contains("provider -lbarecodec"),
        "{diagnostics}"
    );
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
fn expands_macro_includes_for_rebuilds_and_project_library_discovery() {
    let p = Project::temporary("macro-includes");
    let macros = r#"
#define CONCAT_IMPL(a, b) a##b
#define CONCAT(a, b) CONCAT_IMPL(a, b)
#define STRINGIZE_IMPL(x) #x
#define STRINGIZE(x) STRINGIZE_IMPL(x)
#define MAKE_HEADER(base, suffix) STRINGIZE(CONCAT(base, suffix))
#define PLATFORM win32
"#;
    let local_header = "src/bin/driver_win32.h";
    p.write(local_header, "#define DRIVER_VALUE 42\n");
    p.write(
        "src/bin/local.c",
        &format!(
            "{macros}#include MAKE_HEADER(driver_, PLATFORM.h)\n\
             int main(void) {{ return DRIVER_VALUE != 42; }}\n"
        ),
    );
    let first = p.ok(&["run", "local", "--release"]);
    assert!(first.contains("Compiling src/bin/local.c"), "{first}");
    let unchanged = p.ok(&["run", "local", "--release"]);
    assert!(!unchanged.contains("Compiling "), "{unchanged}");
    fs::File::open(p.dir.join(local_header))
        .unwrap()
        .set_modified(std::time::SystemTime::now())
        .unwrap();
    let updated = p.ok(&["run", "local", "--release"]);
    assert!(updated.contains("Compiling src/bin/local.c"), "{updated}");

    // The macro is used in a header-only library and expanded in the program's
    // context. Only one of the two driver libraries should reach the link line.
    p.write(
        "src/libs/config/select.h",
        "#include MAKE_HEADER(PLATFORM/driver_, PLATFORM.h)\n",
    );
    for (platform, value) in [("win32", 42), ("unix_driver", 17)] {
        let header = format!("driver_{platform}.h");
        p.write(
            &format!("src/libs/{platform}/{header}"),
            "int driver_value(void);\n",
        );
        p.write(
            &format!("src/libs/{platform}/driver.c"),
            &format!("#include \"{header}\"\nint driver_value(void) {{ return {value}; }}\n"),
        );
    }
    let source = |macros| {
        format!(
            "{macros}#include \"config/select.h\"\n#include <stdio.h>\n\
             int main(void) {{ printf(\"%d\\n\", driver_value()); }}\n"
        )
    };
    p.write("src/bin/chooser.c", &source(macros));
    let windows = p.ok(&["run", "chooser", "--release"]);
    assert!(windows.lines().any(|line| line == "42"), "{windows}");

    p.write(
        "src/bin/chooser.c",
        &source(&macros.replace("#define PLATFORM win32", "#define PLATFORM unix_driver")),
    );
    let unix = p.ok(&["run", "chooser", "--release"]);
    assert!(unix.lines().any(|line| line == "17"), "{unix}");
}

fn probe_tracking_compiler(p: &Project) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    p.write(
        "compiler",
        r#"#!/bin/sh
for source do :; done
case "$source" in
    src/libs/*) stage=libs ;;
    *) stage=targets ;;
esac
for arg in "$@"; do
    [ "$arg" = -M ] || continue
    echo "$source" >> probes
    if mkdir "$stage-probe-active" 2>/dev/null; then
        tries=0
        while [ ! -f "$stage-probes-overlapped" ] && [ "$tries" -lt 100 ]; do
            sleep 0.02
            tries=$((tries + 1))
        done
        rmdir "$stage-probe-active"
    else
        touch "$stage-probes-overlapped"
    fi
    break
done
exec clang "$@"
"#,
    );
    let compiler = p.dir.join("compiler");
    fs::set_permissions(&compiler, fs::Permissions::from_mode(0o755)).unwrap();
    compiler
}

#[test]
fn nested_header_shadowing_refreshes_macro_library_discovery() {
    let p = Project::temporary("macro-shadow");
    p.write("first/pkg/placeholder", "")
        .write("fallback/pkg/config.h", "#define VALUE 11\n")
        .write("src/libs/choice/api.h", "int choice(void);\n")
        .write("src/libs/choice/api.c", "int choice(void) { return 42; }\n")
        .write(
            "src/bin/main.c",
            r#"#define CONFIG <pkg/config.h>
#include CONFIG
#include <stdio.h>
int main(void) { printf("%d\n", VALUE); }
"#,
        )
        .write(
            "easypp.conf",
            "[[compile]]\npath = 'src/bin/main.c'\nflags = ['-Ifirst', '-Ifallback']\n",
        );
    let run = || p.ok(&["run", "--release"]);
    assert!(run().contains("11\n"));
    p.write(
        "first/pkg/config.h",
        "#include <choice/api.h>\n#define VALUE choice()\n",
    );
    assert!(run().contains("42\n"));
    assert!(!run().contains("Compiling"));
    p.remove("first/pkg/config.h");
    assert!(run().contains("11\n"));
}

#[test]
fn nested_presence_test_refreshes_macro_library_discovery() {
    let p = Project::temporary("macro-presence");
    p.write("sdk/pkg/placeholder", "")
        .write("sdk/default.h", "#define VALUE 11\n")
        .write(
            "src/libs/choice/api.h",
            "int choice(void);\n#define VALUE choice()\n",
        )
        .write("src/libs/choice/api.c", "int choice(void) { return 42; }\n")
        .write(
            "src/bin/main.c",
            r#"#if __has_include(<pkg/optional.h>)
#define CONFIG <choice/api.h>
#else
#define CONFIG <default.h>
#endif
#include CONFIG
#include <stdio.h>
int main(void) { printf("%d\n", VALUE); }
"#,
        )
        .write(
            "easypp.conf",
            "[[compile]]\npath = 'src/bin/main.c'\nflags = ['-Isdk']\n",
        );
    let run = || p.ok(&["run", "--release"]);
    assert!(run().contains("11\n"));
    p.write("sdk/pkg/optional.h", "#error never included\n");
    assert!(run().contains("42\n"));
    assert!(!run().contains("Compiling"));
    p.remove("sdk/pkg/optional.h");
    assert!(run().contains("11\n"));
    std::os::unix::fs::symlink("../../store/flag", p.dir.join("sdk/pkg/optional.h")).unwrap();
    p.write("store/placeholder", "");
    assert!(run().contains("11\n"));
    assert!(!run().contains("Compiling"));
    p.write("store/flag", "");
    assert!(run().contains("42\n"));
    p.remove("store/flag");
    assert!(run().contains("11\n"));
    assert!(!run().contains("Compiling"));
}

#[test]
fn caches_macro_probes_and_invalidates_changed_inputs() {
    let p = Project::temporary("cached-macro-includes");
    let compiler = probe_tracking_compiler(&p);
    p.write(
        "src/bin/demo/main.c",
        "#include \"select.h\"\n#include <stdio.h>\n\
         int main(void) { printf(\"%d\\n\", driver()); }\n",
    );
    p.write(
        "src/bin/demo/select.h",
        "#if __has_include(\"optional.h\")\n#define DRIVER \"new/driver.h\"\n\
         #else\n#define DRIVER \"old/driver.h\"\n#endif\n#include DRIVER\n",
    );
    p.write(
        "src/bin/demo/other.c",
        "#define VALUE_HEADER \"value.h\"\n#include VALUE_HEADER\nint value(void) { return VALUE; }\n",
    )
    .write("src/bin/demo/value.h", "#define VALUE 1\n");
    for (name, value) in [("old", 17), ("new", 42)] {
        p.write(&format!("src/libs/{name}/driver.h"), "int driver(void);\n");
        p.write(
            &format!("src/libs/{name}/driver.c"),
            &format!("int driver(void) {{ return {value}; }}\n"),
        );
    }

    let run = |expected: &str, flags, extra: &[&str]| {
        let out = Command::new(easypp())
            .args(["run", "demo", "--release", "-j4"])
            .args(extra)
            .current_dir(&p.dir)
            .env("CC", &compiler)
            .env("CFLAGS", flags)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
        fs::read_to_string(p.dir.join("probes"))
            .unwrap()
            .lines()
            .count()
    };

    assert_eq!(run("17", "-DOPTION=1", &[]), 2);
    assert!(p.exists("targets-probes-overlapped"));
    assert_eq!(run("17", "-DOPTION=1", &[]), 2);
    assert_eq!(run("17", "-DOPTION=1", &["--no-cache"]), 4);
    p.write("src/bin/demo/value.h", "#define VALUE 2\n");
    assert_eq!(run("17", "-DOPTION=1", &[]), 5);
    assert_eq!(run("17", "-DOPTION=1", &[]), 5);

    p.write("src/bin/demo/optional.h", "");
    assert_eq!(run("42", "-DOPTION=1", &[]), 7);
    assert_eq!(run("42", "-DOPTION=1", &[]), 7);
    assert_eq!(run("42", "-DOPTION=2", &[]), 9);
    assert_eq!(run("42", "-DOPTION=2", &[]), 9);

    // Drop a dependency from an otherwise parseable probe record.
    let path = p.dir.join("build/release/macro-includes.json");
    let before = fs::read_to_string(&path).unwrap();
    let damaged = before.replace("new/driver.h", "old/driver.h");
    assert_ne!(damaged, before);
    fs::write(path, damaged).unwrap();
    assert_eq!(run("42", "-DOPTION=2", &[]), 11);
    assert_eq!(run("42", "-DOPTION=2", &[]), 11);
}

#[test]
fn static_archives_can_run_concurrently_before_linking() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::temporary("parallel-archives");
    p.write("src/libs/base/base.h", "int base(void);\n")
        .write(
            "src/libs/base/base.c",
            "#include \"base.h\"\nint base(void) { return 41; }\n",
        )
        .write("src/libs/derived/derived.h", "int derived(void);\n")
        .write(
            "src/libs/derived/derived.c",
            "#include \"derived.h\"\n#include \"base/base.h\"\nint derived(void) { return base() + 1; }\n",
        )
        .write(
            "src/bin/main.c",
            "#include \"derived/derived.h\"\nint main(void) { return derived() != 42; }\n",
        );

    let archiver = easypp_core::process::executable_in_path("llvm-ar")
        .or_else(|| easypp_core::process::executable_in_path("ar"))
        .unwrap();
    p.write(
        "tools/llvm-ar",
        r#"#!/bin/sh
if mkdir archive-active 2>/dev/null; then
    tries=0
    while [ ! -f archives-overlapped ] && [ "$tries" -lt 100 ]; do
        sleep 0.02
        tries=$((tries + 1))
    done
    rmdir archive-active
else
    touch archives-overlapped
fi
exec "$ARCHIVER" "$@"
"#,
    );
    fs::set_permissions(
        p.dir.join("tools/llvm-ar"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let run = || {
        let out = Command::new(easypp())
            .args(["run", "--release", "-j2"])
            .current_dir(&p.dir)
            .env("ARCHIVER", &archiver)
            .env("PATH", &path)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };

    let first = run();
    assert!(p.exists("archives-overlapped"), "{first}");
    assert!(first.contains("Linking build/release/bin/main"), "{first}");
    let warm = run();
    assert!(
        !warm.contains("Archiving") && !warm.contains("Linking"),
        "{warm}"
    );
}

#[test]
fn macro_probes_overlap_across_libraries_and_executables() {
    let p = Project::temporary("batched-macro-includes");
    let compiler = probe_tracking_compiler(&p);
    for (name, value) in [("left", 41), ("right", 42)] {
        p.write(
            &format!("src/libs/{name}/driver.h"),
            &format!("int {name}(void);\n"),
        )
        .write(
            &format!("src/libs/{name}/config.h"),
            &format!("#define VALUE {value}\n"),
        )
        .write(
            &format!("src/libs/{name}/driver.c"),
            &format!(
                "#define CONFIG_HEADER \"config.h\"\n#include CONFIG_HEADER\n\
                 int {name}(void) {{ return VALUE; }}\n"
            ),
        );
    }
    for (directory, name, value) in [("bin", "left", 41), ("tests", "right", 42)] {
        p.write(
            &format!("src/{directory}/{name}.c"),
            &format!(
                "#define DRIVER_HEADER \"{name}/driver.h\"\n#include DRIVER_HEADER\n\
                 int main(void) {{ return {name}() != {value}; }}\n"
            ),
        );
    }
    let run = |args: &[&str]| {
        let out = Command::new(easypp())
            .args(args)
            .current_dir(&p.dir)
            .env("CC", &compiler)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };

    let first = run(&["-j2", "info", "--release"]);
    assert!(p.exists("libs-probes-overlapped"), "{first}");
    assert!(p.exists("targets-probes-overlapped"), "{first}");
    assert!(!p.exists("build/release/bin/left"));
    let build = || run(&["build", "--release", "--binaries", "--tests", "-j2"]);
    build();
    assert!(p.exists("build/release/bin/left"));
    assert!(p.exists("build/release/tests/right"));
    build();
    let probes = fs::read_to_string(p.dir.join("probes")).unwrap();
    assert_eq!(probes.lines().count(), 4, "{probes}");
}

#[test]
fn visibility_follows_header_edits_and_macro_expansion() {
    let p = Project::temporary("visibility-edits");
    p.write(
        "src/libs/types/types.hpp",
        "#pragma once\nstruct Value {};\n",
    )
    .write(
        "src/libs/wrapper/wrapper.hpp",
        "#include <types/types.hpp>\n",
    )
    .write("src/libs/api/api.hpp", "int value();\n")
    .write(
        "src/libs/api/api.cpp",
        "#include <wrapper/wrapper.hpp>\nint value() { return 1; }\n",
    )
    .write(
        "src/bin/client.cpp",
        "#include <api/api.hpp>\nint main() { return value() != 1; }\n",
    );
    let export = || {
        p.ok(&["export-cmake", "--force"]);
        let read = |dir: &str| fs::read_to_string(p.dir.join(dir).join("CMakeLists.txt")).unwrap();
        assert!(
            read("src/libs/wrapper").contains("target_link_libraries(wrapper INTERFACE types)")
        );
        read("src/libs/api")
    };
    assert!(export().contains("target_link_libraries(api PRIVATE wrapper)"));
    p.write(
        "src/libs/api/api.hpp",
        "#include <wrapper/wrapper.hpp>\nint value();\n",
    );
    assert!(export().contains("target_link_libraries(api PUBLIC wrapper)"));
    p.write("src/libs/api/api.hpp", "int value();\n");
    assert!(export().contains("target_link_libraries(api PRIVATE wrapper)"));
    p.write(
        "src/libs/api/api.hpp",
        "#define HEADER <wrapper/wrapper.hpp>\n#include HEADER\nint value();\n",
    );
    // The compiler reports the full include closure, including types.hpp.
    assert!(export().contains("target_link_libraries(api PUBLIC types wrapper)"));
    p.write(
        "src/libs/api/api.hpp",
        "#define HEADER <stddef.h>\n#include HEADER\nint value();\n",
    );
    assert!(export().contains("target_link_libraries(api PRIVATE wrapper)"));
}

#[test]
fn gcc_link_time_optimization_works_with_static_libraries() {
    if !have("gcc") || !have("g++") || !cfg!(target_os = "linux") {
        return;
    }
    let p = Project::temporary("gcc-lto");
    p.write(
        "src/libs/answer/answer.h",
        "#pragma once\n#ifdef __cplusplus\nextern \"C\"\n#endif\nint answer(void);\n",
    )
    .write(
        "src/libs/answer/answer.c",
        "#include \"answer.h\"\nint answer(void) { return 42; }\n",
    )
    .write(
        "src/libs/shift/shift.hpp",
        "#pragma once\nint shift(int);\n",
    )
    .write(
        "src/libs/shift/shift.cpp",
        "#include \"shift.hpp\"\nint shift(int n) { return n + 1; }\n",
    )
    .write(
        "src/bin/demo.cpp",
        "#include <answer/answer.h>\n#include <shift/shift.hpp>\n\
         int main() { return shift(answer()) != 43; }\n",
    );
    let out = Command::new(easypp())
        .args(["run", "--release"])
        .current_dir(&p.dir)
        .env("CC", "gcc")
        .env("CXX", "g++")
        .env("CFLAGS", "-flto=auto")
        .env("CXXFLAGS", "-flto=auto")
        .env("LDFLAGS", "-flto=auto")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn headers_lead_to_packages_with_other_names() {
    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("header-names");
    let headers = [
        ("GLFW/glfw3.h", Some("glfw3")),
        ("jpeglib.h", Some("libjpeg")),
        ("systemd/sd-daemon.h", Some("libsystemd")),
        ("unicode/unistr.h", Some("icu-i18n")),
        ("xcb/xcb_cursor.h", Some("xcb-cursor")),
        ("GL/glx.h", Some("gl")),
        ("event2/event.h", Some("libevent")),
        ("lzo/lzo1x.h", Some("lzo2")),
        ("brotli/decode.h", Some("libbrotlidec")),
        ("hidapi/hidapi.h", Some("hidapi-hidraw")),
        ("X11/xpm.h", Some("xpm")),
        ("X11/extensions/XShm.h", Some("xext")),
        ("X11/extensions/XKBrules.h", Some("xkbfile")),
        ("X11/fonts/libxfont2.h", Some("xfont2")),
        ("X11/Xaw/Form.h", Some("xaw7")),
        ("gssapi/gssapi.h", Some("krb5-gssapi")),
        ("term.h", Some("tinfo")),
        ("termcap.h", Some("tinfo")),
        ("unistr.h", Some("libunistring")),
        ("wire/wire.h", Some("wire-1")),
        ("wire/wire-glib.h", Some("wire-glib-1")),
        ("pcre2.h", Some("libpcre2-8")),
        // The include folder of a package with another name holds this one.
        ("mysql/mysql.h", Some("mysqlclient")),
        ("python3.14/Python.h", Some("python-3.14-embed")),
        // Several packages share a folder.
        ("samba-4.0/libsmbclient.h", Some("smbclient")),
        // A header-only package's folder can be used by others.
        ("eigen3/Eigen/Core", Some("eigen3")),
        ("SDL2/SDL_image.h", Some("SDL2_image")),
        // The package's own include folder names the library.
        ("SDL_image.h", Some("SDL2_image")),
        ("Python.h", Some("python-3.14-embed")),
        // The folder behind a link names the library.
        ("unrelated.h", Some("libnamed")),
        // A file name alone does not identify the library.
        ("vendor/json.hpp", None),
        // Neither does an inner folder, or one shared with the C library.
        ("spdlogish/fmt/fmt.h", None),
        ("sys/mount.h", None),
    ];
    let mut main = String::new();
    for (header, _) in headers {
        let path = match header {
            "SDL_image.h" => "SDL2/SDL_image.h",
            "Python.h" => "python3.14/Python.h",
            "unrelated.h" => "named/unrelated.h",
            "wire/wire.h" => "wire-1.0/wire/wire.h",
            "wire/wire-glib.h" => "wire-1.0/wire/wire-glib.h",
            _ => header,
        };
        p.write(&format!("sdk/include/{path}"), "#pragma once\n");
        main += &format!("#include <{header}>\n");
    }
    std::os::unix::fs::symlink("named/unrelated.h", p.dir.join("sdk/include/unrelated.h")).unwrap();
    p.write("sdk/platform/wire-config.h", "#pragma once\n");
    for package in [
        "glfw3",
        "libjpeg",
        "libsystemd",
        "systemd",
        "icu-i18n",
        "xcb",
        "xcb-cursor",
        "gl",
        "glx",
        "json",
        "libevent",
        "lzo2",
        "libbrotlicommon",
        "libbrotlidec",
        "hidapi-hidraw",
        "hidapi-libusb",
        "x11",
        "xpm",
        "sdl2",
        "SDL2_image",
        "SDL2_ttf",
        "python-3.14",
        "python-3.14-embed",
        "libnamed",
        "fmt",
        "mount",
        "xext",
        "xaw7",
        "xkbfile",
        "xfont2",
        "krb5-gssapi",
        "ncurses",
        "tinfo",
        "libunistring",
        "wire-1",
        "wire-glib-1",
        "libpcre2-8",
        "libpcre2-32",
        "mysqlclient",
        "ldb",
        "smbclient",
        "eigen3",
        "ceres",
    ] {
        let folder = match package {
            "mysqlclient" => "/mysql",
            // The core package needs an additional platform include directory.
            "wire-1" => "/wire-1.0 -I${pcfiledir}/../platform",
            "wire-glib-1" => "/wire-1.0",
            "ldb" | "smbclient" => "/samba-4.0",
            "eigen3" | "ceres" => "/eigen3",
            "sdl2" | "SDL2_image" | "SDL2_ttf" => "/SDL2",
            "python-3.14" | "python-3.14-embed" => "/python3.14",
            _ => "",
        };
        // These describe the service manager, extension modules that leave
        // Python out, and a header-only library.
        let libs = match package {
            "systemd" | "python-3.14" | "eigen3" => String::new(),
            _ => format!("-l{package}"),
        };
        p.write(
            &format!("sdk/pc/{package}.pc"),
            &format!(
                "Name: {package}\nDescription: test\nVersion: 1\nLibs: {libs}\n\
                 Cflags: -I${{pcfiledir}}/../include{folder}\n"
            ),
        );
    }
    p.write(
        "src/bin/demo.cpp",
        &format!("{main}int main() {{ return 0; }}\n"),
    );
    let out = Command::new(easypp())
        .args(["info", "--explain"])
        .current_dir(&p.dir)
        .env("CPATH", p.dir.join("sdk/include"))
        .env("PKG_CONFIG_LIBDIR", p.dir.join("sdk/pc"))
        .env_remove("PKG_CONFIG_PATH")
        .output()
        .unwrap();
    let out = text(&out);
    for (header, package) in headers {
        let (_, details) = out
            .split_once(&format!("Dependency #include <{header}>"))
            .unwrap_or_else(|| panic!("{header}:\n{out}"));
        let details = details.split("Dependency #include").next().unwrap();
        let provider = details
            .lines()
            .find_map(|line| line.trim().strip_prefix("Provider "));
        assert_eq!(provider, package, "{header}:\n{details}");
    }
}

#[test]
fn icu_headers_link_all_icu_libraries() {
    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("icu-companions");
    p.write("sdk/include/unicode/unistr.h", "int icu_common();\n")
        .write("sdk/include/unicode/ustdio.h", "int icu_stdio();\n");
    for (package, library, function) in [
        ("icu-uc", "icuuc", "icu_common"),
        ("icu-i18n", "icui18n", "icu_international"),
        ("icu-io", "icuio", "icu_stdio"),
    ] {
        let source = format!("sdk/{library}.cpp");
        p.write(&source, &format!("int {function}() {{ return 0; }}\n"));
        p.write(
            &format!("sdk/pc/{package}.pc"),
            &format!(
                "Name: {package}\nDescription: test\nVersion: 1\n\
                 Libs: -L${{pcfiledir}}/../lib -l{library}\n"
            ),
        );
        fs::create_dir_all(p.dir.join("sdk/lib")).unwrap();
        let built = Command::new("clang++")
            .args(["-shared", "-fPIC", &source, "-o"])
            .arg(format!("sdk/lib/lib{library}.so"))
            .current_dir(&p.dir)
            .status();
        assert!(built.unwrap().success());
    }
    p.write("src/libs/words/words.hpp", "#pragma once\nint words();\n")
        .write(
            "src/libs/words/words.cpp",
            "#include \"words.hpp\"\n#include <unicode/unistr.h>\n\
             int words() { return icu_common(); }\n",
        )
        .write(
            "src/bin/direct.cpp",
            "#include <unicode/unistr.h>\n#include <unicode/ustdio.h>\n\
             int main() { return icu_common() + icu_stdio(); }\n",
        )
        .write(
            "src/bin/through.cpp",
            "#include \"words/words.hpp\"\nint main() { return words(); }\n",
        );
    for name in ["direct", "through"] {
        let out = Command::new(easypp())
            .args(["run", name])
            .current_dir(&p.dir)
            .env("CPATH", p.dir.join("sdk/include"))
            .env("PKG_CONFIG_LIBDIR", p.dir.join("sdk/pc"))
            .env_remove("PKG_CONFIG_PATH")
            .output()
            .unwrap();
        assert!(out.status.success(), "{name}:\n{}", text(&out));
    }
}

#[test]
fn stacktrace_links_the_gcc_library() {
    if !have("g++") || !cfg!(target_os = "linux") {
        return;
    }
    let p = Project::temporary("stacktrace");
    p.write("src/bin/demo.cpp", "#include <version>\nint main() {}\n");
    let probe = Command::new("g++")
        .args(["-std=c++23", "-x", "c++", "-", "-o", "probe", "-lstdc++exp"])
        .current_dir(&p.dir)
        .stdin(fs::File::open("/dev/null").unwrap())
        .output()
        .unwrap();
    // Older GCC versions have no such library.
    if text(&probe).contains("stdc++exp") {
        return;
    }
    p.write(
        "src/bin/demo.cpp",
        "#include <stacktrace>\nint main() { return std::stacktrace::current().empty(); }\n",
    );
    p.ok(&["run"]);
}

#[test]
fn a_pin_links_a_library_whose_header_the_compiler_already_finds() {
    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("system-pin");
    p.write("sdk/include/oddly_named.h", "#pragma once\n")
        .write(
            "sdk/pc/provider.pc",
            "Name: provider\nDescription: test\nVersion: 1\nLibs: -lm\n",
        )
        .write(
            "src/bin/demo.c",
            "#include <oddly_named.h>\nint main(void) { return 0; }\n",
        );
    let build = |pin: &str| {
        let out = Command::new(easypp())
            .args(["build", "--release", "-v"])
            .current_dir(&p.dir)
            .env("CPATH", p.dir.join("sdk/include"))
            .env("PKG_CONFIG_LIBDIR", p.dir.join("sdk/pc"))
            .env_remove("PKG_CONFIG_PATH")
            .env("EASYPP_HEADER_PROVIDERS", pin)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    assert!(!build("").contains(" -lm"));
    assert!(build(r#"{"oddly_named.h":"provider"}"#).contains(" -lm"));
}

/// Links a real call after nothing but an `#include`, for the libraries that
/// happen to be installed. The names of these headers, packages and linker
/// inputs differ in many ways, so each row covers a different path.
#[test]
fn common_system_headers_link_a_real_call() {
    const CALLS: &[(&str, &str)] = &[
        ("X11/Xauth.h", "XauFileName() != 0"),
        ("X11/Xcursor/Xcursor.h", "XcursorImageCreate(1, 1) != 0"),
        ("X11/Xlib.h", "XOpenDisplay(0) != 0"),
        ("X11/extensions/Xrandr.h", "XRRQueryExtension(0, 0, 0)"),
        ("archive.h", "archive_version_number()"),
        ("bzlib.h", "BZ2_bzlibVersion() != 0"),
        ("cairo/cairo.h", "cairo_version()"),
        ("curl/curl.h", "curl_version() != 0"),
        ("curses.h", "initscr() != 0"),
        ("dlfcn.h", "dlopen(0, RTLD_NOW) != 0"),
        ("event2/event.h", "event_get_version() != 0"),
        ("expat.h", "XML_ExpatVersion() != 0"),
        ("ffi.h", "ffi_prep_cif(0, FFI_DEFAULT_ABI, 0, 0, 0)"),
        ("fftw3.h", "fftw_malloc(1) != 0"),
        ("fontconfig/fontconfig.h", "FcGetVersion()"),
        ("gmp.h", "mp_set_memory_functions(0, 0, 0), 0"),
        ("gssapi/gssapi.h", "gss_indicate_mechs(0, 0)"),
        ("hdf5.h", "H5open()"),
        ("jpeglib.h", "jpeg_std_error(0) != 0"),
        ("libelf.h", "(int)elf_version(EV_CURRENT)"),
        ("lz4.h", "LZ4_versionNumber()"),
        ("lz4frame.h", "(int)LZ4F_getVersion()"),
        ("lzma.h", "(int)lzma_version_number()"),
        ("math.h", "(int)tgamma(argc)"),
        ("mpfr.h", "mpfr_get_version() != 0"),
        ("openssl/evp.h", "EVP_MD_CTX_new() != 0"),
        ("openssl/ssl.h", "TLS_method() != 0"),
        ("png.h", "png_access_version_number() != 0"),
        ("pthread.h", "pthread_equal(pthread_self(), pthread_self())"),
        ("readline/readline.h", "readline(0) != 0"),
        ("sqlite3.h", "sqlite3_libversion_number()"),
        ("sys/acl.h", "acl_init(1) != 0"),
        ("sys/capability.h", "cap_get_proc() != 0"),
        ("term.h", "tigetnum(\"cols\")"),
        ("termcap.h", "tgetnum(\"co\")"),
        ("tiffio.h", "TIFFGetVersion() != 0"),
        ("unicode/uversion.h", "u_getVersion(0), 0"),
        ("unistr.h", "u8_strlen((const uint8_t *)argv[0])"),
        ("uuid/uuid.h", "uuid_generate(0), 0"),
        ("xcb/xcb.h", "xcb_generate_id(0) != 0"),
        ("xxhash.h", "(int)XXH_versionNumber()"),
        ("zlib.h", "zlibVersion() != 0"),
        ("zstd.h", "(int)ZSTD_versionNumber()"),
    ];
    // Compile each header first, because one can be present but incomplete.
    let p = Project::temporary("common-headers");
    let mut linked = Vec::new();
    for (index, (header, call)) in CALLS.iter().enumerate() {
        // Several of these headers use FILE or size_t without including them.
        let program = format!(
            "#include <stddef.h>\n#include <stdio.h>\n#include <{header}>\n\
             int main(int argc, char **argv) {{ (void)argc; (void)argv; return {call}; }}\n"
        );
        let path = format!("src/bin/call{index}.c");
        p.write(&path, &program);
        let compiled = Command::new("clang")
            .args(["-std=c2x", "-fsyntax-only", &path])
            .current_dir(&p.dir)
            .output()
            .unwrap();
        if compiled.status.success() {
            linked.push(format!("call{index} <{header}>"));
        } else {
            note(&format!("<{header}> is unavailable"));
            p.remove(&path);
        }
    }
    assert!(linked.iter().any(|name| name.contains("<math.h>")));
    let out = p.run(&["build", "--release", "--no-provision"]);
    assert!(
        out.status.success(),
        "{}\n{}",
        linked.join("\n"),
        text(&out)
    );
    for name in &linked {
        let name = name.split(' ').next().unwrap();
        assert!(p.exists(&format!("build/release/bin/{name}")), "{name}");
    }
}

/// Several packages can share one include folder, and their pkg-config files
/// may name nothing but that folder or `/usr/include`. Only the functions in
/// a header tell which of the libraries it needs.
#[test]
#[cfg(target_os = "linux")]
fn headers_in_a_shared_folder_link_the_library_with_their_functions() {
    const CALLS: &[(&str, &str, &str)] = &[
        ("glib-object.h", "gobject-2.0", "g_object_unref(0), 0"),
        ("gio/gio.h", "gio-2.0", "g_file_new_for_path(argv[0]) != 0"),
        ("gmodule.h", "gmodule-2.0", "g_module_supported()"),
        ("gst/gst.h", "gstreamer-1.0", "gst_is_initialized()"),
        (
            "gst/app/gstappsink.h",
            "gstreamer-app-1.0",
            "gst_app_sink_get_type() != 0",
        ),
        (
            "gst/audio/audio.h",
            "gstreamer-audio-1.0",
            "gst_audio_info_new() != 0",
        ),
        (
            "gst/pbutils/pbutils.h",
            "gstreamer-pbutils-1.0",
            "gst_pb_utils_init(), 0",
        ),
        (
            "gst/video/video.h",
            "gstreamer-video-1.0",
            "gst_video_info_new() != 0",
        ),
        ("netlink/genl/genl.h", "libnl-genl-3.0", "genl_connect(0)"),
        (
            "netlink/route/link.h",
            "libnl-route-3.0",
            "rtnl_link_alloc() != 0",
        ),
        ("apr_base64.h", "apr-util-1", "apr_base64_encode_len(argc)"),
        (
            "hb-subset.h",
            "harfbuzz-subset",
            "hb_subset_input_create_or_fail() != 0",
        ),
        ("cholmod.h", "CHOLMOD", "cholmod_start(0)"),
    ];
    let p = Project::temporary("shared-folder-headers");
    let mut linked = Vec::new();
    for (index, (header, package, call)) in CALLS.iter().enumerate() {
        let flags = Command::new("pkg-config")
            .args(["--cflags", package])
            .output()
            .unwrap();
        if !flags.status.success() {
            note(&format!("{package} is unavailable"));
            continue;
        }
        let path = format!("src/bin/call{index}.c");
        p.write(
            &path,
            &format!(
                "#include <{header}>\n\
                 int main(int argc, char **argv) {{ (void)argc; (void)argv; return {call}; }}\n"
            ),
        );
        // An installed package has to work. Otherwise the row itself is wrong.
        let compiled = Command::new("cc")
            .args(["-std=c2x", "-fsyntax-only", &path])
            .args(String::from_utf8(flags.stdout).unwrap().split_whitespace())
            .current_dir(&p.dir)
            .output()
            .unwrap();
        assert!(compiled.status.success(), "{header}: {}", text(&compiled));
        linked.push(format!("call{index} <{header}>"));
    }
    if linked.is_empty() {
        note("no package with a shared include folder is installed");
        return;
    }
    let out = p.run(&["build", "--release", "--no-provision"]);
    assert!(
        out.status.success(),
        "{}\n{}",
        linked.join("\n"),
        text(&out)
    );
    for name in &linked {
        let name = name.split(' ').next().unwrap();
        assert!(p.exists(&format!("build/release/bin/{name}")), "{name}");
    }
}

#[test]
#[cfg(target_os = "linux")]
fn libraries_that_only_ship_a_cmake_package_are_found() {
    let p = Project::temporary("cmake-only-library");
    let sdk = p.dir.join("sdk");
    p.write("sdk/include/trialkit/trial.h", "int trial_value(void);\n")
        .write("sdk/include/trialkit/shared.h", "int trial_value(void);\n")
        .write(
            "sdk/trial.c",
            "int trial_value(void) { return TRIAL_VALUE; }\n",
        );
    fs::create_dir_all(sdk.join("lib")).unwrap();
    for (name, value) in [("trial", 41), ("trial_extra", 0)] {
        let library = format!("sdk/lib/lib{name}.so");
        let status = Command::new("cc")
            .args(["-shared", "-fPIC", "sdk/trial.c", "-o", &library])
            .arg(format!("-DTRIAL_VALUE={value}"))
            .current_dir(&p.dir)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let target = |name: &str, library: &str| {
        format!(
            "add_library({name} SHARED IMPORTED)\nset_target_properties({name} PROPERTIES\n  INTERFACE_COMPILE_DEFINITIONS \"TRIAL_STEP=1\"\n  INTERFACE_INCLUDE_DIRECTORIES \"${{_IMPORT_PREFIX}}/include/trialkit\"\n  IMPORTED_LOCATION_RELEASE \"${{_IMPORT_PREFIX}}/lib/lib{library}.so\"\n  IMPORTED_NO_SONAME_RELEASE TRUE\n)\nset_property(TARGET {name} APPEND PROPERTY IMPORTED_CONFIGURATIONS RELEASE)\n"
        )
    };
    let prefix =
        "get_filename_component(_IMPORT_PREFIX \"${CMAKE_CURRENT_LIST_DIR}/../../..\" ABSOLUTE)\n";
    let export = |targets: &str| {
        p.write(
            "sdk/lib/cmake/trialkit-1.2/trialkit-targets.cmake",
            &format!("{prefix}{targets}"),
        );
    };
    let one = target("Kit::trial", "trial");
    export(&one);
    p.write(
        "sdk/lib/cmake/trialkit-1.2/trialkit-config.cmake",
        "include(\"${CMAKE_CURRENT_LIST_DIR}/trialkit-targets.cmake\")\n",
    )
    .write(
        "src/bin/show.c",
        "#include <trial.h>\n#include <stdio.h>\nint main(void) { printf(\"value %d\\n\", trial_value() + TRIAL_STEP); }\n",
    );
    let run = |args: &[&str], pin: Option<&str>| {
        let mut command = Command::new(easypp());
        command
            .args(args)
            .current_dir(&p.dir)
            .env("LDFLAGS", format!("-L{}", sdk.join("lib").display()));
        if let Some(pin) = pin {
            command.env("EASYPP_HEADER_PROVIDERS", pin);
        }
        let out = command.output().unwrap();
        (out.status.success(), text(&out))
    };
    let (ok, out) = run(&["run", "--release"], None);
    assert!(ok && out.contains("value 42"), "{out}");
    let (_, out) = run(&["build", "--release"], None);
    assert!(!out.contains("Compiling"), "{out}");
    // The variable that CMake itself reads works too, without LDFLAGS.
    let out = Command::new(easypp())
        .args(["run", "--release"])
        .current_dir(&p.dir)
        .env("CMAKE_PREFIX_PATH", &sdk)
        .output()
        .unwrap();
    assert!(text(&out).contains("value 42"), "{}", text(&out));
    // The local prefix may contain CMake targets even without a pkgconfig directory.
    p.write("easypp.conf", "pkg_config_prefix = 'sdk'\n");
    let out = Command::new(easypp())
        .args(["run", "--release"])
        .current_dir(&p.dir)
        .env_remove("CMAKE_PREFIX_PATH")
        .env_remove("LDFLAGS")
        .env_remove("LIBRARY_PATH")
        .output()
        .unwrap();
    assert!(
        out.status.success() && text(&out).contains("value 42"),
        "{}",
        text(&out)
    );
    p.remove("easypp.conf");
    let (_, out) = run(&["info", "--explain", "--release"], None);
    assert!(out.contains("Provider Kit::trial"), "{out}");
    assert!(out.contains("CMake package trialkit"), "{out}");

    if have("cmake") && have("ninja") {
        let (ok, out) = run(&["export-cmake"], None);
        assert!(ok, "{out}");
        let prefix = format!("-DCMAKE_PREFIX_PATH={}", sdk.display());
        for args in [
            &[
                "-S",
                ".",
                "-B",
                "build-cmake",
                "-G",
                "Ninja",
                "-DCMAKE_BUILD_TYPE=Release",
                &prefix,
            ][..],
            &["--build", "build-cmake"],
        ] {
            let out = Command::new("cmake")
                .args(args)
                .current_dir(&p.dir)
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", text(&out));
        }
        let out = Command::new(p.dir.join("build-cmake/show"))
            .output()
            .unwrap();
        assert!(text(&out).contains("value 42"), "{}", text(&out));
    }

    // Two targets share the folder, and nothing says which one has the header.
    export(&format!("{one}{}", target("Kit::extra", "trial_extra")));
    p.write(
        "src/bin/show.c",
        "#include <shared.h>\n#include <stdio.h>\nint main(void) { printf(\"value %d\\n\", trial_value() + TRIAL_STEP); }\n",
    );
    let (ok, out) = run(&["build", "--release"], None);
    assert!(!ok);
    assert!(
        out.contains(
            "'shared.h' is in the include folders of several CMake targets: Kit::extra, Kit::trial."
        ),
        "{out}"
    );
    for (pin, value) in [("Kit::trial", "value 42"), ("Kit::extra", "value 1")] {
        let pin = format!("{{\"shared.h\":\"{pin}\"}}");
        let (ok, out) = run(&["run", "--release"], Some(&pin));
        assert!(ok && out.contains(value), "{out}");
    }

    // The settings of the target need something easypp cannot find.
    export(&one.replace(
        "  IMPORTED_NO_SONAME",
        "  INTERFACE_LINK_LIBRARIES \"Absent::library\"\n  IMPORTED_NO_SONAME",
    ));
    let (ok, out) = run(&["build", "--release"], None);
    assert!(!ok);
    assert!(
        out.contains("belongs to the CMake target Kit::trial, but easypp found no package for its dependency Absent::library"),
        "{out}"
    );
}

/// `<config.h>` is how Autoconf and Meson projects include their own settings.
#[test]
fn config_header_belongs_to_the_project() {
    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("own-config-header");
    p.write("sdk/include/tracer/config.h", "#define VALUE 1\n")
        .write("sdk/include/tracer/more.h", "#define MORE_HEADER <stddef.h>\n")
        .write(
            "sdk/pc/tracer.pc",
            "Name: tracer\nDescription: fixture\nVersion: 1\nCflags: -I${pcfiledir}/../include/tracer\n",
        )
        .write("src/libs/calc/config.h", "#define VALUE 40\n")
        .write("src/libs/calc/calc.h", "int calc(void);\n")
        // The macro makes easypp ask the compiler for the includes.
        .write(
            "src/libs/calc/parts/calc.c",
            "#include <more.h>\n#include MORE_HEADER\n#include <config.h>\n#include \"../calc.h\"\nint calc(void) { return VALUE; }\n",
        )
        .write("src/bin/app/config.h", "#define VALUE 2\n")
        .write(
            "src/bin/app/main.c",
            "#include <more.h>\n#include <config.h>\n#include \"calc/calc.h\"\nint main(void) { return calc() + VALUE != 42; }\n",
        );
    let run = |args: &[&str]| {
        let out = Command::new(easypp())
            .args(args)
            .current_dir(&p.dir)
            .env("PKG_CONFIG_PATH", p.dir.join("sdk/pc"))
            .output()
            .unwrap();
        (out.status.success(), text(&out))
    };
    let (ok, out) = run(&["run", "--release"]);
    assert!(ok, "{out}");
    if have("cmake") && have("ninja") {
        let (ok, out) = run(&["export-cmake"]);
        assert!(ok, "{out}");
        for args in [
            &["-S", ".", "-B", "out", "-G", "Ninja"][..],
            &["--build", "out"],
        ] {
            let out = Command::new("cmake")
                .args(args)
                .current_dir(&p.dir)
                .env("PKG_CONFIG_PATH", p.dir.join("sdk/pc"))
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", text(&out));
        }
        let status = Command::new(p.dir.join("out/app")).status().unwrap();
        assert!(status.success());
    }

    // The header of another library needs its folder, whatever is installed.
    p.write(
        "src/tests/check.c",
        "#include \"config.h\"\nint main(void) { return VALUE != 40; }\n",
    );
    let (ok, out) = run(&["build", "--tests", "--release"]);
    assert!(!ok, "{out}");
    assert!(out.contains("write #include \"calc/config.h\""), "{out}");
}

/// GLib, GObject and GIO share one include folder, which only glib-2.0.pc names.
#[test]
fn a_header_links_the_library_with_its_functions() {
    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("shared-include-folder");
    p.write("sdk/include/kit-1/kit.h", "int kit_base(void);\n")
        .write(
            "sdk/include/kit-1/extra/part.h",
            "#pragma once\n#ifdef __cplusplus\nextern \"C\" {\n#endif\n#define KIT_EXPORT(type, name, args) type name args\nKIT_EXPORT(int, kit_extra_value, (void));\n#ifdef __cplusplus\n}\n#endif\n",
        )
        .write("sdk/include/kit-1/kit-all.h", "#include <extra/part.h>\n");
    fs::create_dir_all(p.dir.join("sdk/lib")).unwrap();
    for (name, source, requires, folder) in [
        ("kit", "int kit_base(void) { return 2; }", "", "/kit-1"),
        (
            "extra",
            "int kit_extra_value(void) { return 40; }",
            "kit >= 1",
            "",
        ),
        ("other", "int kit_other(void) { return 0; }", "kit", ""),
    ] {
        p.write(
            &format!("sdk/pc/{name}-1.pc"),
            &format!("Name: {name}\nDescription: fixture\nVersion: 1\nRequires: {}\nCflags: -I${{pcfiledir}}/../include{folder}\nLibs: -L${{pcfiledir}}/../lib -l{name}\n", requires.replace("kit", "kit-1")),
        )
        .write("sdk/part.c", source);
        let status = Command::new("cc")
            .args(["-shared", "-fPIC", "sdk/part.c", "-o"])
            .arg(format!("sdk/lib/lib{name}.so"))
            .current_dir(&p.dir)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let run = |args: &[&str]| {
        let out = Command::new(easypp())
            .args(args)
            .current_dir(&p.dir)
            .env("PKG_CONFIG_PATH", p.dir.join("sdk/pc"))
            .env("LD_LIBRARY_PATH", p.dir.join("sdk/lib"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    // Directly, and through a header that only includes others.
    for header in ["extra/part.h", "kit-all.h"] {
        p.write(
            "src/bin/show.c",
            &format!("#include <{header}>\nint main(void) {{ return kit_extra_value() != 40; }}\n"),
        );
        run(&["run", "--release"]);
        let info = run(&["info", "--explain", "--release"]);
        assert!(info.contains("Provider extra-1"), "{info}");
    }
    p.write(
        "src/bin/show.c",
        "#include <kit.h>\nint main(void) { return kit_base() != 2; }\n",
    );
    let info = run(&["info", "--explain", "--release"]);
    assert!(info.contains("Provider kit-1"), "{info}");

    // Including a header through the parent directory must still select
    // the library exporting its functions, even when the folder has another name.
    p.write("sdk/include/bundle/part.h", "int kit_extra_value(void);\n")
        .write(
            "src/bin/show.c",
            "#include <bundle/part.h>\nint main(void) { return kit_extra_value() != 40; }\n",
        );
    for name in ["kit", "extra"] {
        let path = format!("sdk/pc/{name}-1.pc");
        p.write(
            &path,
            &format!(
                "Name: {name}\nDescription: fixture\nVersion: 1\n\
                 Cflags: -I{0}/sdk/include/bundle\nLibs: -L{0}/sdk/lib -l{name}\n",
                p.dir.display()
            ),
        );
    }
    let out = Command::new(easypp())
        .args(["run", "--release"])
        .current_dir(&p.dir)
        .env("CPATH", p.dir.join("sdk/include"))
        .env("LD_LIBRARY_PATH", p.dir.join("sdk/lib"))
        .env("PKG_CONFIG_LIBDIR", p.dir.join("sdk/pc"))
        .env_remove("PKG_CONFIG_PATH")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn relative_folders_in_package_files_do_not_match_project_headers() {
    if !have("pkg-config") {
        return;
    }
    let p = Project::temporary("relative-package");
    // Arch Linux installs draco.pc and the AWS SDK's files like this.
    p.write(
        "sdk/pc/relative.pc",
        "Name: relative\nDescription: fixture\nVersion: 1\nCflags: -Iinclude\nLibs: -Llib -lrelative\n",
    )
    .write("include/easypp_own.h", "int own(void);\n")
    .write(
        "src/bin/app.c",
        "#include \"easypp_own.h\"\nint main(void) { return 0; }\n",
    );
    let run = |args: &[&str], paths: std::path::PathBuf| {
        let out = Command::new(easypp())
            .args(args)
            .current_dir(&p.dir)
            .env("PKG_CONFIG_PATH", paths)
            .output()
            .unwrap();
        text(&out)
    };
    let absolute = p.dir.join("sdk/pc");
    let explained = run(&["info", "--explain"], absolute.clone());
    assert!(!explained.contains("Provider relative"), "{explained}");
    let message = run(&["run", "--no-provision"], absolute);
    assert!(
        message.contains("file not found") || message.contains("No such file"),
        "{message}"
    );
    assert!(message.contains("where easypp does not look"), "{message}");

    // A relative search path does lead to relative folders that mean something.
    p.write(
        "sdk/pc/relative.pc",
        "Name: relative\nDescription: fixture\nVersion: 1\nCflags: -I${pcfiledir}/../../include\nLibs: -lm\n",
    );
    let explained = run(&["info", "--explain"], "sdk/pc".into());
    assert!(explained.contains("Provider relative"), "{explained}");
}
