use super::support::*;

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
fn catches_a_header_edited_between_compilation_and_object_publication() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::temporary("edit-during-compile");
    p.write("src/bin/value.h", "#define VALUE 11\n")
        .write(
            "src/bin/app.c",
            "#include \"value.h\"\n#include <stdio.h>\nint main(void) { printf(\"%d\\n\", VALUE); }\n",
        )
        .write("clang", r#"#!/bin/sh
clang "$@" || exit 1
case " $* " in
    *" -c src/bin/app.c "*)
        if [ ! -e changed ]; then
            echo '#define VALUE 42' >src/bin/value.h
            touch changed
            touch build/release/obj/bin/app.c.o
        fi ;;
esac
"#);
    let compiler = p.dir.join("clang");
    fs::set_permissions(&compiler, fs::Permissions::from_mode(0o755)).unwrap();
    let run = || {
        let out = Command::new(easypp())
            .current_dir(&p.dir)
            .args(["run", "--release"])
            .env("CC", &compiler)
            .env("CCACHE_DISABLE", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    assert!(run().contains("11\n"));
    assert!(p.exists("changed"));
    let rebuilt = run();
    assert!(rebuilt.contains("42\n"), "{rebuilt}");
    assert!(!run().contains("Compiling"));
}

#[test]
fn newly_visible_headers_change_optional_and_shadowed_includes() {
    for (include, added) in [
        ("#include \"value.h\"", "src/bin/value.h"),
        ("#include <value.h>", "first/value.h"),
        ("#include <pkg/value.h>", "first/pkg/value.h"),
        ("#include \"pkg/value.h\"", "src/bin/pkg/value.h"),
        ("#include \"wrapper.h\"", "first/pkg/value.h"),
        (
            "#if __has_include(\"pkg/optional.h\")\n#include \"pkg/optional.h\"\n#else\n#define VALUE 11\n#endif",
            "src/bin/pkg/optional.h",
        ),
        (
            "#if __has_include(\"optional.h\")\n#include \"optional.h\"\n#else\n#define VALUE 11\n#endif",
            "src/bin/optional.h",
        ),
    ] {
        let p = Project::temporary("new-header");
        // Adding a file here won't change the search root's timestamp.
        p.write("first/pkg/placeholder.txt", "")
            .write("src/bin/pkg/placeholder.txt", "")
            .write("src/bin/wrapper.h", "#include <pkg/value.h>\n")
            .write("fallback/pkg/value.h", "#define VALUE 11\n");
        p.write("fallback/value.h", "#define VALUE 11\n").write(
            "src/bin/app.c",
            &format!(
                "{include}\n#include <stdio.h>\nint main(void) {{ printf(\"%d\\n\", VALUE); }}\n"
            ),
        );
        let run = || {
            let out = Command::new(easypp())
                .current_dir(&p.dir)
                .args(["run", "--release"])
                .env("CPPFLAGS", "-Ifirst -Ifallback")
                .env("CCACHE_DIR", p.dir.join("ccache"))
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", text(&out));
            text(&out)
        };
        assert!(run().contains("11\n"));
        if include.starts_with("#include") {
            p.write("src/bin/CMakeLists.txt", "# unrelated sibling\n");
            p.write("first/pkg/CMakeLists.txt", "# unrelated sibling\n");
            p.write("fallback/pkg/CMakeLists.txt", "# unrelated sibling\n");
            p.write("src/bin/pkg/CMakeLists.txt", "# unrelated sibling\n");
            let unchanged = run();
            assert!(!unchanged.contains("Compiling"), "{include}: {unchanged}");
        }
        p.write(added, "#define VALUE 42\n");
        let changed = run();
        assert!(changed.contains("42\n"), "{include}: {changed}");
        assert!(!run().contains("Compiling"));
        p.remove(added);
        assert!(run().contains("11\n"));
    }
}

#[test]
fn nested_headers_shadow_compiler_selected_dependencies_without_a_clean_build() {
    for (case, includes, flags) in [
        ("forced", "", r#", "-include", "pkg/config.h""#),
        ("imacros", "", r#", "-imacros", "pkg/config.h""#),
        (
            "macro",
            "#define CONFIG <pkg/config.h>\n#include CONFIG",
            "",
        ),
        ("external", "#include <wrapper.h>", ""),
    ] {
        let p = Project::temporary(case);
        p.write("first/pkg/placeholder", "")
            .write("fallback/wrapper.h", "#include <pkg/config.h>\n")
            .write("fallback/pkg/config.h", "#define VALUE 11\n")
            .write(
                "easypp.conf",
                &format!(
                    "[[compile]]\npath = 'src/bin/main.c'\nflags = ['-I./first', '-I./fallback'{flags}]\n"
                ),
            )
            .write(
                "src/bin/main.c",
                &format!(
                    "{includes}\n#include <stdio.h>\nint main(void) {{ printf(\"%d\\n\", VALUE); }}\n"
                ),
            );
        let run = || p.ok(&["run", "--release"]);
        assert!(run().contains("11\n"));
        p.write("first/pkg/unrelated.h", "");
        assert!(!run().contains("Compiling"), "{case}");
        p.write("first/pkg/config.h", "#define VALUE 42\n");
        let changed = run();
        assert!(changed.contains("42\n"), "{case}: {changed}");
        assert!(!run().contains("Compiling"), "{case}");
        p.remove("first/pkg/config.h");
        assert!(run().contains("11\n"), "{case}");
    }
}

#[test]
fn unrelated_parent_change_does_not_invalidate_a_different_presence_test() {
    let p = Project::temporary("parent-presence");
    p.write(".env", "CPPFLAGS=-Isdk -Isdk -Isdk\n")
        .write("sdk/feature/config.h", "#define BASE 11\n")
        .write(
            "sdk/feature/internal/wrapper.h",
            r#"#include "../config.h"
#if defined(__has_include)
#if __has_include(<optional/value.h>)
#define VALUE 42
#endif
#endif
#ifndef VALUE
#define VALUE BASE
#endif
"#,
        )
        .write("sdk/optional/placeholder", "")
        .write(
            "src/bin/main.c",
            "#include <feature/internal/wrapper.h>\n#include <stdio.h>\nint main(void) { printf(\"%d\\n\", VALUE); }\n",
        );
    let run = || p.ok(&["run", "--release"]);
    assert!(run().contains("11\n"));
    p.write("profile.dat", "unrelated\n");
    let unchanged = p.ok(&["build", "--release", "--explain"]);
    assert!(!unchanged.contains("Compiling"), "{unchanged}");
    p.write("sdk/optional/value.h", "");
    assert!(run().contains("42\n"));
    p.remove("sdk/optional/value.h");
    assert!(run().contains("11\n"));
}

#[test]
fn nested_header_presence_without_an_include_changes_the_result() {
    for cc in ["clang", "gcc"].into_iter().filter(|cc| have(cc)) {
        let p = Project::temporary("header-presence");
        p.write("sdk/pkg/config/placeholder", "").write(
            "src/bin/main.c",
            r#"#include <stdio.h>
#if __has_include ( <pkg/config/optional.h> )
#define VALUE 42
#else
#define VALUE 11
#endif
int main(void) { printf("%d\n", VALUE); }
"#,
        );
        let run = || {
            let result = Command::new(easypp())
                .current_dir(&p.dir)
                .env("CC", cc)
                .env("CPPFLAGS", "-Isdk")
                .env("CCACHE_DIR", p.dir.join("ccache"))
                .args(["run", "--release"])
                .output()
                .unwrap();
            assert!(result.status.success(), "{}", text(&result));
            text(&result)
        };
        assert!(run().contains("11\n"));
        p.write(
            "sdk/pkg/config/optional.h",
            "#error must never include this file\n",
        );
        let changed = run();
        assert!(changed.contains("42\n"), "{cc}: {changed}");
        assert!(!run().contains("Compiling"));
        p.remove("sdk/pkg/config");
        assert!(run().contains("11\n"), "{cc}");

        // A dangling header link can become usable without any change
        // to the directory containing the link.
        p.write("sdk/pkg/config/placeholder", "")
            .write("store/empty/placeholder", "")
            .write("store/full/optional.h", "#error never included\n");
        let current = p.dir.join("store/current");
        std::os::unix::fs::symlink(
            "../../../store/current/optional.h",
            p.dir.join("sdk/pkg/config/optional.h"),
        )
        .unwrap();
        for (dir, expected) in [("empty", "11\n"), ("full", "42\n"), ("empty", "11\n")] {
            std::os::unix::fs::symlink(dir, &current).unwrap();
            let changed = run();
            assert!(changed.contains(expected), "{cc} {dir}: {changed}");
            assert!(!run().contains("Compiling"), "{cc} {dir}");
            fs::remove_file(&current).unwrap();
        }
    }
}

/// Removing a whole search root leaves no changed directory below it.
/// A checkout path that is not UTF-8 must keep the presence-test record.
#[cfg(unix)]
#[test]
fn removed_search_roots_and_native_checkout_paths_keep_presence_tests_fresh() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    for cc in ["clang", "gcc"].into_iter().filter(|cc| have(cc)) {
        for native in [false, true] {
            let mut p = Project::temporary("removed-search-root");
            if native {
                p.dir.set_file_name(OsStr::from_bytes(b"checkout-\xff"));
            }
            p.write("sdk/pkg/config/placeholder", "").write(
                "src/bin/main.c",
                r#"#include <stdio.h>
#if __has_include(<pkg/config/optional.h>)
#define VALUE 42
#else
#define VALUE 11
#endif
int main(void) { printf("%d\n", VALUE); }
"#,
            );
            let run = || {
                let result = Command::new(easypp())
                    .current_dir(&p.dir)
                    .env("CC", cc)
                    .env("CPPFLAGS", "-Isdk")
                    .env("CCACHE_DIR", p.dir.join("ccache"))
                    .args(["run", "--release"])
                    .output()
                    .unwrap();
                assert!(result.status.success(), "{}", text(&result));
                text(&result)
            };
            assert!(run().contains("11\n"));
            p.write("sdk/pkg/config/optional.h", "#error never included\n");
            let added = run();
            assert!(added.contains("42\n"), "{cc} native={native}: {added}");
            p.remove("sdk");
            let removed = run();
            assert!(removed.contains("11\n"), "{cc} native={native}: {removed}");
            let warm = run();
            assert!(!warm.contains("Compiling"), "{cc} native={native}: {warm}");
        }
    }
}

/// A quoted include searches the source's directory and `-include` searches
/// the working directory before any explicit root.
#[test]
fn headers_outside_explicit_roots_shadow_macro_and_forced_includes() {
    for (case, includes, flags, added) in [
        (
            "quoted-macro",
            "#define CONFIG \"pkg/config.h\"\n#include CONFIG",
            "",
            "src/bin/pkg/config.h",
        ),
        (
            "forced",
            "",
            r#", "-include", "pkg/config.h""#,
            "pkg/config.h",
        ),
        ("flat-forced", "", r#", "-include", "config.h""#, "config.h"),
        ("flat-macros", "", r#", "-imacros", "config.h""#, "config.h"),
        ("long-forced", "", r#", "--include=config.h""#, "config.h"),
        (
            "header-macro",
            "#include \"sub/driver.h\"",
            "",
            "src/bin/sub/pkg/config.h",
        ),
    ] {
        let p = Project::temporary(case);
        p.write("first/placeholder", "")
            .write("pkg/placeholder", "")
            .write("src/bin/pkg/placeholder", "")
            .write("src/bin/sub/pkg/placeholder", "")
            .write("src/bin/sub/driver.h", "#define CONFIG \"pkg/config.h\"\n#include CONFIG\n")
            .write("fallback/config.h", "#define VALUE 11\n")
            .write("fallback/pkg/config.h", "#define VALUE 11\n")
            .write(
                "easypp.conf",
                &format!(
                    "[[compile]]\npath = 'src/bin/main.c'\nflags = ['-I./first', '-I./fallback'{flags}]\n"
                ),
            )
            .write(
                "src/bin/main.c",
                &format!(
                    "{includes}\n#include <stdio.h>\nint main(void) {{ printf(\"%d\\n\", VALUE); }}\n"
                ),
            );
        let run = || p.ok(&["run", "--release"]);
        assert!(run().contains("11\n"), "{case}");
        assert!(!run().contains("Compiling"), "{case}");
        p.write(added, "#define VALUE 42\n");
        let changed = run();
        assert!(changed.contains("42\n"), "{case}: {changed}");
        assert!(!run().contains("Compiling"), "{case}");
    }
}

#[cfg(unix)]
#[test]
fn forced_header_follows_a_redirect_beyond_the_depfile_path() {
    use std::os::unix::fs::symlink;

    let p = Project::temporary("redirected-forced");
    p.write("first/config.h", "#define VALUE 11\n")
        .write("second/config.h", "#define VALUE 42\n")
        .write("sdk/placeholder", "")
        .write(
            "easypp.conf",
            "[[compile]]\npath = 'src/bin/main.c'\nflags = ['-Isdk', '-include', 'selected.h']\n",
        )
        .write(
            "src/bin/main.c",
            "#include <stdio.h>\nint main(void) { printf(\"%d\\n\", VALUE); }\n",
        );
    let current = p.dir.join("current");
    symlink("first", &current).unwrap();
    symlink("../current/config.h", p.dir.join("sdk/selected.h")).unwrap();
    let run = || p.ok(&["run", "--release"]);
    assert!(run().contains("11\n"));
    assert!(!run().contains("Compiling"));
    fs::remove_file(&current).unwrap();
    symlink("second", &current).unwrap();
    assert!(run().contains("42\n"));
    assert!(!run().contains("Compiling"));
}

/// Switching first/mid/current changes only the directory that holds the link.
#[cfg(unix)]
#[test]
fn switching_an_intermediate_symlink_in_a_search_root_selects_new_headers() {
    use std::os::unix::fs::symlink;

    for (case, include) in [
        ("literal", "#include <mid/current/pkg/config.h>"),
        (
            "macro",
            "#define CONFIG <mid/current/pkg/config.h>\n#include CONFIG",
        ),
    ] {
        let p = Project::temporary(case);
        p.write("v1/pkg/placeholder", "")
            .write("v2/pkg/config.h", "#define VALUE 42\n")
            .write("first/mid/placeholder", "")
            .write("fallback/mid/current/pkg/config.h", "#define VALUE 11\n")
            .write(
                "easypp.conf",
                "[[compile]]\npath = 'src/bin/main.c'\nflags = ['-Ifirst', '-Ifallback']\n",
            )
            .write(
                "src/bin/main.c",
                &format!(
                    "{include}\n#include <stdio.h>\nint main(void) {{ printf(\"%d\\n\", VALUE); }}\n"
                ),
            );
        let link = p.dir.join("first/mid/current");
        symlink("../../v1", &link).unwrap();
        let run = || p.ok(&["run", "--release"]);
        assert!(run().contains("11\n"), "{case}");
        assert!(!run().contains("Compiling"), "{case}");
        fs::remove_file(&link).unwrap();
        symlink("../../v2", &link).unwrap();
        let changed = run();
        assert!(changed.contains("42\n"), "{case}: {changed}");
        assert!(!run().contains("Compiling"), "{case}");
    }
}

#[test]
fn newly_visible_headers_in_response_files_and_environment_paths() {
    for (variable, extension, value) in [
        ("CPPFLAGS", "c", "@flags.rsp"),
        ("CPPFLAGS", "c", "'-Wp,-I,first dir,-Ifallback'"),
        (
            "CPPFLAGS",
            "c",
            "'--include-directory=first dir' --include-directory fallback",
        ),
        (
            "CPPFLAGS",
            "cpp",
            "-Xpreprocessor -I -Xpreprocessor 'first dir' -Xpreprocessor -Ifallback",
        ),
        ("CPATH", "c", "first dir:fallback"),
        ("C_INCLUDE_PATH", "c", "first dir:fallback"),
        ("CPLUS_INCLUDE_PATH", "cpp", "first dir:fallback"),
    ] {
        let p = Project::temporary("header-paths");
        p.write(
            &format!("src/bin/app.{extension}"),
            "#include <pkg/value.h>\n#include <stdio.h>\nint main(void) { printf(\"%d\\n\", VALUE); }\n",
        )
        .write("first dir/pkg/placeholder", "")
        .write("fallback/pkg/value.h", "#define VALUE 11\n")
        .write("flags.rsp", "@nested.rsp\n")
        .write("nested.rsp", "-I 'first dir' -Ifallback\n");
        let run = || {
            let out = Command::new(easypp())
                .current_dir(&p.dir)
                .env_remove("CPATH")
                .env_remove("C_INCLUDE_PATH")
                .env_remove("CPLUS_INCLUDE_PATH")
                .env(variable, value)
                .args(["run", "--release"])
                .output()
                .unwrap();
            assert!(out.status.success(), "{variable}: {}", text(&out));
            out
        };
        assert_eq!(run().stdout, b"11\n");
        assert!(!text(&run()).contains("Compiling"), "{variable}");
        p.write("first dir/pkg/value.h", "#define VALUE 42\n");
        let out = run();
        assert_eq!(out.stdout, b"42\n", "{variable}={value}: {}", text(&out));
        assert!(!text(&run()).contains("Compiling"), "{variable}");
        p.remove("first dir/pkg/value.h");
        assert_eq!(run().stdout, b"11\n");
    }
}

#[test]
fn rebuilds_after_dependency_file_is_truncated() {
    let p = Project::temporary("short-depfile");
    p.write("src/bin/value.h", "#define VALUE 11\n");
    p.write(
        "src/bin/app.c",
        "#include \"value.h\"\n#include <stdio.h>\nint main(void) { printf(\"%d\\n\", VALUE); }\n",
    );
    let run = || p.ok(&["run", "--release"]);
    assert!(run().contains("11\n"));
    // The remaining rule still parses, but no longer mentions value.h.
    p.write("build/release/obj/bin/app.c.o.d", "app.o: src/bin/app.c\n");
    p.write("src/bin/value.h", "#define VALUE 42\n");
    let changed = run();
    assert!(changed.contains("42\n"), "{changed}");
    assert!(!run().contains("Compiling"));
}

#[test]
fn rebuilds_replaced_outputs_without_following_symlinks() {
    use std::os::unix::fs::symlink;
    let p = Project::temporary("replaced-outputs");
    p.write(
        "src/bin/app.c",
        "#include <stdio.h>\nint main(void) { puts(\"original\"); }\n",
    );
    p.write(
        "src/bin/other.c",
        "#include <stdio.h>\nint main(void) { puts(\"other\"); }\n",
    );
    let build = || p.ok(&["build", "--release"]);
    build();
    let bin = p.dir.join("build/release/bin");
    let app = bin.join("app");
    fs::copy(bin.join("other"), &app).unwrap();
    let repaired = build();
    assert!(
        repaired.contains("Linking build/release/bin/app"),
        "{repaired}"
    );
    assert!(!repaired.contains("Compiling"), "{repaired}");
    let other = fs::read(bin.join("other")).unwrap();
    fs::remove_file(&app).unwrap();
    symlink("other", &app).unwrap();
    build();
    assert!(!app.is_symlink());
    assert_eq!(fs::read(bin.join("other")).unwrap(), other);
    assert!(p.ok(&["run", "--release", "app"]).contains("original\n"));
    p.write("build/release/obj/bin/app.c.o", "");
    let repaired = build();
    assert!(repaired.contains("Compiling src/bin/app.c"), "{repaired}");
    assert!(
        !repaired.contains("Compiling src/bin/other.c"),
        "{repaired}"
    );
    assert!(!build().contains("Linking"));
}

#[test]
fn checks_the_sdk_soname_even_on_cached_builds() {
    let p = Project::temporary("sdk-soname");
    let companion = p.dir.join("sdk/lib/libmosaic_json.so");
    p.write(
        "sdk/include/mosaic/json.hpp",
        "extern \"C\" int json_value();\n",
    )
    .write("link/json.c", "int json_value(void) { return 42; }\n")
    .write("src/libs/wire/wire.hpp", "int wire();\n")
    .write(
        "src/libs/wire/wire.cpp",
        "#include \"wire.hpp\"\n#include <mosaic/json.hpp>\nint wire() { return json_value(); }\n",
    )
    .write(
        "src/bin/app.cpp",
        "#include \"wire/wire.hpp\"\nint main() { return wire() != 42; }\n",
    );
    // The files have the same linker name. Only their embedded ABI names differ.
    fs::create_dir_all(p.dir.join("sdk/lib")).unwrap();
    let library = |output: &Path, abi: u32| {
        let out = Command::new("clang")
            .current_dir(&p.dir)
            .args([
                "-shared",
                "-fPIC",
                "link/json.c",
                &format!("-Wl,-soname,libmosaic_json.so.{abi}"),
                "-o",
            ])
            .arg(output)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
    };
    library(Path::new("link/libmosaic_json.so"), 7);
    std::os::unix::fs::symlink("libmosaic_json.so", p.dir.join("link/libmosaic_json.so.7"))
        .unwrap();
    let build = |linkage| {
        Command::new(easypp())
            .current_dir(&p.dir)
            .env("CPLUS_INCLUDE_PATH", p.dir.join("sdk/include"))
            .env("LDFLAGS", "-L link -Wl,-rpath-link,link")
            .env("PKG_CONFIG_LIBDIR", p.dir.join("pc"))
            .env_remove("PKG_CONFIG_PATH")
            .args(["build", "--release", "--linkage", linkage])
            .output()
            .unwrap()
    };
    for (mode, artifact) in [("static", "bin/app"), ("shared", "lib/libwire.so")] {
        library(&companion, 7);
        let matched = build(mode);
        assert!(matched.status.success(), "{}", text(&matched));
        library(&companion, 8);
        let mixed = build(mode);
        let log = text(&mixed);
        assert!(!mixed.status.success() && !log.contains("Linking"), "{log}");
        for expected in [
            "Shared library mismatch",
            artifact,
            "libmosaic_json.so.8",
            "libmosaic_json.so.7",
        ] {
            assert!(log.contains(expected), "{log}");
        }
        let retried = build(mode);
        let log = text(&retried);
        assert!(
            !retried.status.success() && log.contains("Linking"),
            "{log}"
        );
        assert!(log.contains("Shared library mismatch"), "{log}");
    }

    // With no reference library in the include prefix we cannot infer a mismatch.
    p.remove("sdk/lib/libmosaic_json.so");
    let split = build("shared");
    assert!(split.status.success(), "{}", text(&split));
    library(&companion, 8);

    // An unused -lmosaic_json dropped by --as-needed cannot cause a conflict.
    p.write(
        "src/libs/wire/wire.cpp",
        "#include \"wire.hpp\"\n#include <mosaic/json.hpp>\nint wire() { return 42; }\n",
    );
    let unused = build("shared");
    assert!(unused.status.success(), "{}", text(&unused));
}

#[test]
fn discovers_libraries_added_to_an_explicit_linker_search_path() {
    let p = Project::temporary("explicit-library-search");
    p.write(
        "src/bin/main.c",
        "#include <easypp_fixture.h>\nint main(void) { return 0; }\n",
    )
    .write("sdk/include/easypp_fixture.h", "");
    let explain = |flags| {
        let out = Command::new(easypp())
            .current_dir(&p.dir)
            .env("CPATH", p.dir.join("sdk/include"))
            .env("LDFLAGS", flags)
            .args(["info", "--explain"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    let provider = "Provider -leasypp_fixture";
    assert!(!explain("-Lsdk/lib").contains(provider));
    p.write("sdk/lib/libeasypp_fixture.a", "");
    assert!(explain("-Lsdk/lib").contains(provider));
    assert!(explain("-L sdk/lib").contains(provider));
    p.remove("sdk/lib/libeasypp_fixture.a");
    assert!(!explain("-L sdk/lib").contains(provider));
}

fn external_archive(p: &Project, dir: &str, value: i32) {
    p.write(
        &format!("{dir}/value.c"),
        &format!("int value(void) {{ return {value}; }}"),
    );
    for (program, args) in [
        ("clang", &["-c", "value.c"][..]),
        ("ar", &["rcs", "libexternal.a", "value.o"][..]),
    ] {
        assert!(
            Command::new(program)
                .args(args)
                .current_dir(p.dir.join(dir))
                .status()
                .unwrap()
                .success()
        );
    }
}

fn run_with_link_flags(project: &Project, flags: &str) -> std::process::Output {
    Command::new(easypp())
        .current_dir(&project.dir)
        .env("LDFLAGS", flags)
        .args(["run", "--release"])
        .output()
        .unwrap()
}

#[test]
fn relinks_when_a_linker_script_changes_or_disappears() {
    let p = Project::temporary("linker-script");
    p.write(
        "src/bin/app.c",
        "#include <stdio.h>\nextern const unsigned char result[];\nint main(void) { printf(\"%u\\n\", (unsigned)result[0]); }\n",
    )
    .write("flags.rsp", "-T 'layout file'\n")
    .write("root.ld", "/* INCLUDE missing */ INCLUDE part.ld\n")
    .write("sdk/part.ld", "INCLUDE \"nested layout\"\n");
    for (flags, script) in [
        ("-T layout", "layout"),
        ("-Tlayout", "layout"),
        ("-Wl,--script=layout", "layout"),
        ("-Xlinker --script -Xlinker layout", "layout"),
        ("-Wl,@flags.rsp", "layout file"),
        ("-Lsdk -Lbackup -Wl,-T,layout", "sdk/layout"),
        ("-Lsdk -Wl,-T,root.ld", "sdk/nested layout"),
    ] {
        let run = || run_with_link_flags(&p, flags);
        let layout = |value| {
            format!(
                "SECTIONS {{ .custom : {{ result = .; BYTE({value}) }} }} INSERT AFTER .rodata;\n"
            )
        };
        if script == "sdk/layout" {
            p.write("backup/layout", &layout(7));
        }
        for value in [11, 42] {
            p.write(script, &layout(value));
            let out = run();
            assert!(out.status.success(), "{flags}: {}", text(&out));
            assert_eq!(
                out.stdout,
                format!("{value}\n").as_bytes(),
                "{flags}: {}",
                text(&out)
            );
            if value == 42 {
                assert!(!text(&out).contains("Compiling"), "{flags}");
            }
            let warm = run();
            assert!(
                warm.status.success() && !text(&warm).contains("Linking"),
                "{flags}: {}",
                text(&warm)
            );
        }
        p.remove(script);
        if script == "sdk/layout" {
            // The new first match is older than the executable.
            let fallback = run();
            assert_eq!(fallback.stdout, b"7\n", "{flags}: {}", text(&fallback));
            p.remove("backup/layout");
        }
        assert!(!run().status.success(), "{flags}");
    }
}

#[test]
fn relinks_when_a_script_selects_additional_archives() {
    let p = Project::temporary("linker-script-group");
    p.write(
        "src/bin/app.c",
        "#include <stdio.h>\nint value(void);\nint main(void) { printf(\"%d\\n\", value()); }\n",
    )
    .write("root.ld", "INCLUDE archives.ld\n")
    .write("archives.ld", "GROUP(sdk/libexternal.a)\n");
    let run = || run_with_link_flags(&p, "-Wl,root.ld");
    external_archive(&p, "sdk", 11);
    let first = run();
    assert_eq!(first.stdout, b"11\n", "{}", text(&first));
    external_archive(&p, "sdk", 42);
    let changed = run();
    assert_eq!(changed.stdout, b"42\n", "{}", text(&changed));
    assert!(!text(&changed).contains("Compiling"));
    let explain = Command::new(easypp())
        .current_dir(&p.dir)
        .env("LDFLAGS", "-Wl,root.ld")
        .args(["build", "--release", "--explain"])
        .output()
        .unwrap();
    assert!(explain.status.success(), "{}", text(&explain));
    assert!(
        text(&explain).contains("untracked inputs in linker script archives.ld"),
        "{}",
        text(&explain)
    );
    p.remove("sdk/libexternal.a");
    assert!(!run().status.success());
}

#[test]
fn relinks_when_the_export_map_changes() {
    let p = Project::temporary("version-script");
    p.write(
        "src/bin/app.c",
        "#include <dlfcn.h>\n#include <stdio.h>\nvoid INCLUDE(void) {}\nint answer(void) { return 11; }\nint main(void) { puts(dlsym(NULL, \"answer\") ? \"public\" : \"hidden\"); }\n",
    );
    for flags in [
        "-rdynamic -Wl,--version-script=exports.map -ldl",
        "-rdynamic -Wl,--version-script,exports.map -ldl",
    ] {
        let run = || run_with_link_flags(&p, flags);
        p.write("exports.map", "{ global: answer; local: *; };\n");
        let out = run();
        assert_eq!(out.stdout, b"public\n", "{flags}: {}", text(&out));
        // INCLUDE here is an exported symbol, not a linker script directive.
        p.write("exports.map", "{ global: INCLUDE; main; local: *; };\n");
        let changed = run();
        assert_eq!(changed.stdout, b"hidden\n", "{flags}: {}", text(&changed));
        assert!(!text(&changed).contains("Compiling"));
        let warm = run();
        assert!(
            warm.status.success() && !text(&warm).contains("Linking"),
            "{}",
            text(&warm)
        );
    }
}

#[test]
fn relinks_when_external_archives_change_or_disappear() {
    let p = Project::temporary("external-link");
    p.write(
        "src/bin/app.c",
        "#include <stdio.h>\nint value(void);\nint main(void) { printf(\"%d\\n\", value()); }\n",
    );
    p.write("driver.rsp", "-Wl,@link.rsp\n")
        .write("link.rsp", "-Lsdk @names.rsp\n")
        .write("names.rsp", "-lexternal\n");
    for flags in [
        "sdk/libexternal.a",
        "-Lsdk -lexternal",
        "-L sdk -l:libexternal.a",
        "-Wl,sdk/libexternal.a",
        "-Wl,-L,sdk,-lexternal",
        "-Wl,--library-path=sdk,--library=external",
        "-Xlinker -L -Xlinker sdk -Xlinker -lexternal",
        "-Wl,@link.rsp",
        "@driver.rsp",
        "-lexternal",
    ] {
        let run = || {
            let mut command = Command::new(easypp());
            if flags == "-lexternal" {
                command.env("LIBRARY_PATH", p.dir.join("sdk"));
            } else {
                command.env_remove("LIBRARY_PATH");
            }
            command
                .current_dir(&p.dir)
                .env("LDFLAGS", flags)
                .args(["run", "--release"])
                .output()
                .unwrap()
        };
        external_archive(&p, "sdk", 11);
        let first = run();
        assert_eq!(first.stdout, b"11\n", "{flags}: {}", text(&first));
        assert!(!text(&run()).contains("Linking"), "{flags}");
        external_archive(&p, "sdk", 42);
        let changed = run();
        assert_eq!(changed.stdout, b"42\n", "{flags}: {}", text(&changed));
        assert!(!text(&changed).contains("Compiling"), "{flags}");
        assert!(!text(&run()).contains("Linking"), "{flags}");
        p.remove("sdk/libexternal.a");
        assert!(!run().status.success(), "{flags}");
    }
}

#[test]
fn relinks_when_a_parent_symlink_selects_an_older_sdk() {
    use std::os::unix::fs::symlink;

    let p = Project::temporary("sdk-symlink");
    p.write(
        "src/bin/app.c",
        "#include <stdio.h>\nint value(void);\nint main(void) { printf(\"%d\\n\", value()); }\n",
    );
    // Both versions and their library directories predate the first link.
    external_archive(&p, "sdk/a/lib", 11);
    external_archive(&p, "sdk/b/lib", 42);
    let current = p.dir.join("sdk/current");
    symlink(&current, p.dir.join("sdk/stable")).unwrap();
    symlink("current/lib/libexternal.a", p.dir.join("sdk/libexternal.a")).unwrap();
    for flags in [
        "sdk/current/lib/libexternal.a",
        "-Lsdk/current/lib -lexternal",
        "sdk/stable/lib/libexternal.a",
        "sdk/libexternal.a",
    ] {
        for (sdk, expected) in [("a", "11\n"), ("b", "42\n")] {
            symlink(sdk, &current).unwrap();
            let run = || {
                Command::new(easypp())
                    .current_dir(&p.dir)
                    .env("LDFLAGS", flags)
                    .args(["run", "--release"])
                    .output()
                    .unwrap()
            };
            let output = run();
            assert_eq!(
                output.stdout,
                expected.as_bytes(),
                "{flags}: {}",
                text(&output)
            );
            if sdk == "b" {
                assert!(!text(&output).contains("Compiling"), "{flags}");
            }
            assert!(!text(&run()).contains("Linking"), "{flags}");
            std::fs::remove_file(&current).unwrap();
        }
    }
}

/// Moving a prepared tree into place keeps every pathname and the older
/// timestamps of its files. No symlinks are involved.
#[test]
fn recompiles_and_relinks_when_an_sdk_tree_is_moved_into_place() {
    let p = Project::temporary("sdk-replaced");
    p.write(
        "src/bin/app.c",
        "#include <value.h>\n#include <stdio.h>\nint value(void);\n\
         int main(void) { printf(\"%d %d\\n\", VALUE, value()); }\n",
    );
    for (sdk, header, archive) in [("sdk", "1", 2), ("next", "3", 4)] {
        p.write(
            &format!("{sdk}/include/value.h"),
            &format!("#define VALUE {header}\n"),
        );
        external_archive(&p, &format!("{sdk}/lib"), archive);
    }
    // These only take effect when an earlier root starts to provide them.
    p.write("fallback/include/value.h", "#define VALUE 5\n")
        .write("empty/include/placeholder", "")
        .write("later/include/value.h", "#define VALUE 6\n");
    external_archive(&p, "fallback/lib", 7);
    external_archive(&p, "empty/lib", 0);
    p.remove("empty/lib/libexternal.a");
    external_archive(&p, "later/lib", 8);
    let run = |cppflags: &str, ldflags: &str| {
        let out = Command::new(easypp())
            .current_dir(&p.dir)
            .env("CPPFLAGS", cppflags)
            .env("LDFLAGS", ldflags)
            .args(["run", "--release"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        out
    };
    let swap = |from: &str, to: &str, aside: &str| {
        fs::rename(p.dir.join(from), p.dir.join(aside)).unwrap();
        fs::rename(p.dir.join(to), p.dir.join(from)).unwrap();
    };
    let header = ("-Isdk/include", "-Lfallback/lib -lexternal");
    assert_eq!(run(header.0, header.1).stdout, b"1 7\n");
    swap("sdk", "next", "previous");
    let out = run(header.0, header.1);
    assert_eq!(out.stdout, b"3 7\n", "{}", text(&out));
    assert!(!text(&run(header.0, header.1)).contains("Compiling"));
    swap("sdk", "previous", "next");

    let archive = ("-Ifallback/include", "-Lsdk/lib -lexternal");
    assert_eq!(run(archive.0, archive.1).stdout, b"5 2\n");
    swap("sdk", "next", "previous");
    let out = run(archive.0, archive.1);
    assert_eq!(out.stdout, b"5 4\n", "{}", text(&out));
    assert!(text(&out).contains("Linking"), "{}", text(&out));
    assert!(!text(&out).contains("Compiling"), "{}", text(&out));
    assert!(!text(&run(archive.0, archive.1)).contains("Linking"));

    // An earlier search root that held no candidate is replaced by one that does.
    let shadow = (
        "-Iempty/include -Ilater/include",
        "-Lempty/lib -Llater/lib -lexternal",
    );
    assert_eq!(run(shadow.0, shadow.1).stdout, b"6 8\n");
    swap("empty", "fallback", "spare");
    let out = run(shadow.0, shadow.1);
    assert_eq!(out.stdout, b"5 7\n", "{}", text(&out));
    assert!(!text(&run(shadow.0, shadow.1)).contains("Compiling"));
}

/// Every cluster node and every recreated container has its own copy of the
/// system headers, with other inode numbers but the same times and sizes.
#[cfg(unix)]
#[test]
fn another_machine_reuses_objects_when_its_system_headers_are_the_same() {
    let p = Project::temporary("another-machine");
    p.write(
        "src/bin/app.c",
        "#include <value.h>\n#include <stdio.h>\nint main(void) { printf(\"%d\\n\", VALUE); }\n",
    );
    let time = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    for (sdk, value) in [("sdk", "1"), ("copy", "1"), ("other", "22")] {
        p.write(
            &format!("{sdk}/include/value.h"),
            &format!("#define VALUE {value}\n"),
        );
        let header = p.dir.join(sdk).join("include/value.h");
        let file = fs::File::options().write(true).open(header).unwrap();
        file.set_modified(time).unwrap();
    }
    let run = || {
        let out = Command::new(easypp())
            .current_dir(&p.dir)
            .env("CPPFLAGS", "-Isdk/include")
            .args(["run", "--release"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    let replace_sdk = |from: &str| {
        fs::rename(p.dir.join("sdk"), p.dir.join(format!("before-{from}"))).unwrap();
        fs::rename(p.dir.join(from), p.dir.join("sdk")).unwrap();
    };
    // The third field of a stamp names the machine that ran the command.
    let move_to_another_machine = || {
        for output in ["obj/bin/.easypp-stamps/app.c.o", "bin/.easypp-stamps/app"] {
            let path = p.dir.join("build/release").join(output);
            let stamp = fs::read_to_string(&path).unwrap();
            let (header, command) = stamp.split_once('\n').unwrap();
            let mut fields: Vec<_> = header.split(' ').collect();
            fields[2] = "0";
            fs::write(path, format!("{}\n{command}", fields.join(" "))).unwrap();
        }
    };
    assert!(run().contains("Compiling"));
    move_to_another_machine();
    replace_sdk("copy");
    let same = run();
    assert!(
        !same.contains("Compiling") && !same.contains("Linking"),
        "{same}"
    );
    // Different headers still count, although they are older than the object.
    replace_sdk("other");
    let changed = run();
    assert!(
        changed.contains("Compiling") && changed.contains("22\n"),
        "{changed}"
    );
}

/// Creating the target of a dangling header link changes neither the link
/// nor any directory on its path. This also applies to top-level names.
#[cfg(unix)]
#[test]
fn a_dangling_header_link_in_an_earlier_root_selects_its_new_target() {
    use std::os::unix::fs::symlink;
    for cc in ["clang", "gcc"].into_iter().filter(|cc| have(cc)) {
        for name in ["pkg/value.h", "value.h"] {
            let p = Project::temporary("dangling-header");
            p.write(
                "src/bin/main.c",
                &format!(
                    "#include <{name}>\n#include <stdio.h>\n\
                     int main(void) {{ printf(\"%d\\n\", VALUE); }}\n"
                ),
            )
            .write(&format!("fallback/{name}"), "#define VALUE 11\n");
            let link = p.dir.join("first").join(name);
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            let target = p.dir.join("optional.h");
            symlink(&target, &link).unwrap();
            let run = || {
                let out = Command::new(easypp())
                    .current_dir(&p.dir)
                    .env("CC", cc)
                    .env("CPPFLAGS", "-Ifirst -Ifallback")
                    .env("CCACHE_DISABLE", "1")
                    .args(["run", "--release"])
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{}", text(&out));
                out
            };
            assert_eq!(run().stdout, b"11\n", "{cc} {name}");
            assert!(!text(&run()).contains("Compiling"), "{cc} {name}");
            p.write("optional.h", "#define VALUE 42\n");
            let out = run();
            assert_eq!(out.stdout, b"42\n", "{cc} {name}: {}", text(&out));
            assert!(!text(&run()).contains("Compiling"), "{cc} {name}");
        }
    }
}

/// `CC='cc -Lsdk/lib'` is a supported fixed driver argument. The archive it
/// selects must be tracked exactly like one selected through LDFLAGS.
#[test]
fn fixed_driver_library_paths_track_the_selected_archive() {
    for cc in ["clang", "gcc"].into_iter().filter(|cc| have(cc)) {
        let p = Project::temporary("driver-search");
        p.write(
            "src/bin/app.c",
            "#include <stdio.h>\nint value(void);\nint main(void) { printf(\"%d\\n\", value()); }\n",
        );
        external_archive(&p, "sdk/lib", 11);
        external_archive(&p, "next", 42);
        let driver = if cc == "clang" {
            "clang -Lsdk/lib -Qunused-arguments"
        } else {
            "gcc -Lsdk/lib"
        };
        let run = || {
            let out = Command::new(easypp())
                .current_dir(&p.dir)
                .env("CC", driver)
                .env("LDFLAGS", "-lexternal")
                .env("CCACHE_DISABLE", "1")
                .args(["run", "--release"])
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", text(&out));
            out
        };
        assert_eq!(run().stdout, b"11\n", "{cc}");
        assert!(!text(&run()).contains("Linking"), "{cc}");
        fs::copy(
            p.dir.join("next/libexternal.a"),
            p.dir.join("sdk/lib/libexternal.a"),
        )
        .unwrap();
        let out = run();
        assert_eq!(out.stdout, b"42\n", "{cc}: {}", text(&out));
        assert!(text(&out).contains("Linking"), "{cc}: {}", text(&out));
        assert!(!text(&out).contains("Compiling"), "{cc}: {}", text(&out));
        assert!(!text(&run()).contains("Linking"), "{cc}");
    }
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
fn a_new_sibling_of_an_external_header_shadows_the_fallback() {
    let p = Project::temporary("external-quoted");
    p.write(
        "src/bin/app.c",
        "#include <pkg/api.h>\n#include <stdio.h>\nint main(void) { printf(\"%d\\n\", VALUE); }\n",
    )
    .write("sdk/pkg/api.h", "#include \"value.h\"\n")
    .write("fallback/value.h", "#define VALUE 11\n");
    let run = || {
        let out = Command::new(easypp())
            .current_dir(&p.dir)
            .env("CPPFLAGS", "-Isdk -Ifallback")
            .args(["run", "--release"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        out
    };
    assert_eq!(run().stdout, b"11\n");
    p.write("sdk/pkg/unrelated.h", "");
    assert!(!text(&run()).contains("Compiling"));
    p.write("sdk/pkg/value.h", "#define VALUE 42\n");
    assert_eq!(run().stdout, b"42\n");
    assert!(!text(&run()).contains("Compiling"));
    p.remove("sdk/pkg/value.h");
    assert_eq!(run().stdout, b"11\n");
}

#[test]
fn recompiles_when_an_sdk_symlink_selects_older_headers() {
    use std::os::unix::fs::symlink;

    let p = Project::temporary("header-symlink");
    p.write(
        "src/bin/app.c",
        "#include <value.h>\n#include <stdio.h>\nint main(void) { printf(\"%d\\n\", VALUE); }\n",
    )
    .write("sdk/a/include/value.h", "#define VALUE 11\n")
    .write("sdk/b/include/value.h", "#define VALUE 42\n")
    .write("sdk/empty/include/placeholder", "")
    .write("fallback/value.h", "#define VALUE 73\n");
    let current = p.dir.join("sdk/current");
    symlink("current", p.dir.join("sdk/stable")).unwrap();
    let run = |flags| {
        let out = Command::new(easypp())
            .current_dir(&p.dir)
            .env("CPPFLAGS", flags)
            .args(["run", "--release"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        out
    };
    // All headers predate the first build. The last switch shadows a
    // fallback header, so the old depfile has no path through current.
    for flags in [
        "-Isdk/current/include -Ifallback",
        "-Isdk/stable/include -Ifallback",
    ] {
        for (sdk, expected) in [
            ("a", "11\n"),
            ("b", "42\n"),
            ("empty", "73\n"),
            ("a", "11\n"),
        ] {
            symlink(sdk, &current).unwrap();
            let out = run(flags);
            assert_eq!(
                out.stdout,
                expected.as_bytes(),
                "{flags} {sdk}: {}",
                text(&out)
            );
            assert!(!text(&run(flags)).contains("Compiling"));
            fs::remove_file(&current).unwrap();
        }
    }
}

#[test]
fn recompiles_when_a_relative_header_link_changes_indirectly() {
    use std::os::unix::fs::symlink;

    let p = Project::temporary("header-link-chain");
    p.write(
        "src/bin/app.c",
        "#include <config.h>\n#include <stdio.h>\nint main(void) { printf(\"%d\\n\", VALUE); }\n",
    )
    .write("sdk/first/config.h", "#define VALUE 11\n")
    .write("sdk/second/config.h", "#define VALUE 42\n")
    .write("view/placeholder", "")
    .write(
        "easypp.conf",
        "[[compile]]\npath = 'src/bin/app.c'\nflags = ['-Iview']\n",
    );
    let current = p.dir.join("sdk/current");
    symlink("first", &current).unwrap();
    symlink("../sdk/current/config.h", p.dir.join("view/config.h")).unwrap();
    let run = || p.ok(&["run", "--release"]);
    assert!(run().contains("11\n"));
    p.write("sdk/unrelated", "");
    assert!(!run().contains("Compiling"));
    fs::remove_file(&current).unwrap();
    symlink("second", &current).unwrap();
    assert!(run().contains("42\n"));
    assert!(!run().contains("Compiling"));
}

#[test]
fn tracks_external_headers_in_depfiles() {
    let sdk = tempfile::tempdir().unwrap();
    let header = sdk.path().join("settings.h");
    fs::write(&header, "#define SETTINGS_VALUE 13\n").unwrap();
    let p = Project::temporary("external-header");
    p.write(
        "src/bin/main.c",
        "#include <settings.h>\n#include <stdio.h>\nint main(void) { printf(\"value=%d\\n\", SETTINGS_VALUE); }\n",
    )
    .write(
        "src/bin/unrelated.c",
        "int main(void) { return 0; }\n",
    );

    let run = |args: &[&str]| {
        let out = Command::new(easypp())
            .args(args)
            .current_dir(&p.dir)
            .env("CPPFLAGS", format!("-isystem '{}'", sdk.path().display()))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };

    run(&["build", "--release"]);
    assert!(run(&["run", "--release", "main"]).contains("value=13"));
    let unchanged = run(&["build", "--release"]);
    assert!(!unchanged.contains("Compiling "), "{unchanged}");

    fs::write(&header, "#define SETTINGS_VALUE 42\n").unwrap();
    let rebuilt = run(&["build", "--release"]);
    assert!(rebuilt.contains("Compiling src/bin/main.c"), "{rebuilt}");
    assert!(
        !rebuilt.contains("Compiling src/bin/unrelated.c"),
        "{rebuilt}"
    );
    assert!(run(&["run", "--release", "main"]).contains("value=42"));
}

#[test]
fn restored_timestamps_invalidate_objects_and_library_discovery() {
    let p = Project::temporary("restore-mtime");
    let main = |lib: &str| {
        format!(
            "#include \"{lib}/api.h\"\n#include <stdio.h>\nint main(void) {{ printf(\"%d\\n\", {lib}()); }}\n"
        )
    };
    for lib in ["one", "two"] {
        p.write(
            &format!("src/libs/{lib}/api.h"),
            &format!("int {lib}(void);\n"),
        );
        p.write(
            &format!("src/libs/{lib}/value.c"),
            &format!("#include \"value.h\"\nint {lib}(void) {{ return VALUE; }}\n"),
        );
    }
    let header = "src/libs/one/value.h";
    let src = "src/bin/app.c";
    p.write(header, "#define VALUE 11\n")
        .write("src/libs/two/value.h", "#define VALUE 73\n")
        .write(src, &main("one"));
    let replace = |path: &str, contents: &str| {
        let file = fs::File::options()
            .write(true)
            .open(p.dir.join(path))
            .unwrap();
        let original = file.metadata().unwrap().modified().unwrap();
        p.write(path, contents);
        file.set_modified(original).unwrap();
    };
    let run = || p.ok(&["run", "--release"]);
    assert!(run().contains("11\n"));
    replace(header, "#define VALUE 42\n");
    let changed = run();
    assert!(changed.contains("42\n"), "{changed}");
    replace(src, &main("two"));
    let switched = run();
    assert!(switched.contains("73\n"), "{switched}");
    assert!(!run().contains("Compiling"));
}

#[test]
#[cfg(unix)]
fn replacing_a_snapshot_header_refreshes_literal_and_macro_dependencies() {
    use std::os::unix::fs::PermissionsExt;

    for (directive, extra) in [("#include", ""), ("#define SELECT", "#include SELECT\n")] {
        let p = Project::temporary("snapshot-header");
        p.write(
            "easypp.conf",
            "[[compile]]\npath='src/bin/main.c'\nflags=['-Isdk']\n",
        )
        .write(
            "src/bin/main.c",
            &format!(
                "#include <live/select.h>\n{extra}#include <stdio.h>\n\
                 int main(void) {{ printf(\"%d\\n\", value()); }}\n"
            ),
        );
        // Keep the search root and src tree unchanged when switching copies.
        fs::create_dir_all(p.dir.join("sdk/live")).unwrap();
        let header = p.dir.join("sdk/live/select.h");
        for (lib, value) in [("one", 11), ("two", 42)] {
            p.write(
                &format!("src/libs/{lib}/api.h"),
                &format!("int {lib}(void);\n#define value {lib}\n"),
            )
            .write(
                &format!("src/libs/{lib}/api.c"),
                &format!("int {lib}(void) {{ return {value}; }}\n"),
            );
            let stored = p.dir.join(format!("{lib}.h"));
            fs::write(&stored, format!("{directive} <{lib}/api.h>\n")).unwrap();
            let file = fs::File::open(&stored).unwrap();
            file.set_modified(std::time::UNIX_EPOCH).unwrap();
            file.set_permissions(fs::Permissions::from_mode(0o444))
                .unwrap();
        }
        for (lib, value) in [("one", 11), ("two", 42)] {
            fs::hard_link(p.dir.join(format!("{lib}.h")), &header).unwrap();
            let output = p.ok(&["run", "--release"]);
            assert!(output.contains(&format!("{value}\n")), "{output}");
            assert!(!p.ok(&["run", "--release"]).contains("Compiling"));
            fs::remove_file(&header).unwrap();
        }
    }
}

#[test]
fn touching_a_header_recompiles_only_its_users() {
    let p = Project::temporary("incremental-header");
    p.write(
        "src/bin/main.c",
        "#include \"demo/api.h\"\nint main(void) { return demo_0() != 1; }\n",
    )
    .write("src/libs/demo/api.h", "int demo_0(void);\n")
    .write("src/libs/demo/wrapper.h", "#include \"detail.h\"\n");
    let header = "src/libs/demo/detail.h";
    p.write(header, "#define DEMO_VALUE 1\n");

    for index in 0..99 {
        let contents = if index < 3 {
            format!("#include \"wrapper.h\"\nint demo_{index}(void) {{ return DEMO_VALUE; }}\n")
        } else {
            format!("int demo_{index}(void) {{ return 1; }}\n")
        };
        p.write(&format!("src/libs/demo/unit_{index:02}.c"), &contents);
    }

    let build_steps = || {
        let output = p.ok(&["build", "--release", "-j4"]);
        let mut steps: Vec<_> = output
            .lines()
            .map(str::trim_start)
            .filter(|line| {
                ["Compiling ", "Archiving ", "Linking "]
                    .iter()
                    .any(|verb| line.starts_with(verb))
            })
            .map(str::to_owned)
            .collect();
        steps.sort();
        steps
    };

    let first = build_steps();
    assert_eq!(
        first
            .iter()
            .filter(|step| step.starts_with("Compiling "))
            .count(),
        100
    );
    let unchanged = build_steps();
    assert!(unchanged.is_empty(), "{unchanged:?}");

    fs::File::open(p.dir.join(header))
        .unwrap()
        .set_modified(std::time::SystemTime::now())
        .unwrap();
    assert_eq!(
        build_steps(),
        [
            "Archiving libdemo.a",
            "Compiling src/libs/demo/unit_00.c",
            "Compiling src/libs/demo/unit_01.c",
            "Compiling src/libs/demo/unit_02.c",
            "Linking build/release/bin/main",
        ]
    );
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
    assert!(output.contains("gcc -std=c2x"), "{output}");
    assert!(output.contains("g++ -std=c++2b"), "{output}");
    assert!(output.contains("-Wl,--build-id=sha1"), "{output}");
    assert!(!run("compiler/one").contains("Compiling"));
    assert!(run("compiler/two").contains("Compiling"));
}

/// Intel's icpx 2023 and Clang 16 know C++23 only as c++2b. Discovery
/// must use that spelling too when it asks the compiler about an include.
/// The nvcc_wrapper of Kokkos knows -MD but passes -MP on without it.
#[test]
fn compilers_that_only_know_c2b_build_and_find_packages() {
    use std::os::unix::fs::PermissionsExt;

    if !have("g++") {
        return;
    }
    let p = Project::temporary("older-spelling");
    p.write(
        "older-cxx",
        "#!/bin/sh\nfor arg; do\n  case \"$arg\" in -std=*23|-MP) echo \"invalid value $arg\" >&2; exit 1 ;; esac\ndone\nexec g++ \"$@\"\n",
    )
    .write("src/thirdparty/dep/dep.hpp", "int dep();\n")
    .write("src/thirdparty/dep/dep.cpp", "#include \"dep.hpp\"\nint dep() { return 0; }\n")
    .write(
        "src/bin/app.cpp",
        "#ifdef HAVE_CUDA\n#include <cuda_runtime.h>\n#endif\n#include <dep.hpp>\nint main() { return dep(); }\n",
    );
    let wrapper = p.dir.join("older-cxx");
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(easypp())
        .args(["run", "--release", "--verbose"])
        .current_dir(&p.dir)
        .env("CXX", &wrapper)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(!text(&out).contains("cudart"), "{}", text(&out));
}

/// Kokkos's nvcc_wrapper hands an unknown -std to the host compiler even when
/// a later one replaces it.
#[test]
fn a_project_standard_replaces_the_default() {
    use std::os::unix::fs::PermissionsExt;

    if !have("g++") {
        return;
    }
    let p = Project::temporary("one-standard");
    p.write(
        "one-standard-cxx",
        "#!/bin/sh\nn=0\nfor arg; do\n  case \"$arg\" in -std=*) n=$((n+1)) ;; esac\ndone\n[ $n -le 1 ] || { echo \"$n standards\" >&2; exit 1; }\nexec g++ \"$@\"\n",
    )
    .write(
        "easypp.conf",
        "[[compile]]\npath = \"src\"\nflags = [\"-std=c++20\"]\n",
    )
    .write(
        "src/bin/app.cpp",
        "static_assert(__cplusplus == 202002L);\nint main() {}\n",
    );
    let wrapper = p.dir.join("one-standard-cxx");
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(easypp())
        .args(["build", "--release"])
        .current_dir(&p.dir)
        .env("CXX", &wrapper)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn loads_environment_profiles_and_compiler_arguments() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::temporary("env-profile");
    let wrapper = p.dir.join("tools/zig wrapper");
    p.write(
        "tools/zig wrapper",
        "#!/bin/sh\ncase \"$1\" in\n  cc) driver=clang ;;\n  c++) driver=clang++ ;;\n  *) exit 99 ;;\nesac\nshift\nexec \"$driver\" \"$@\"\n",
    )
    .write("src/bin/probe/value.c", "int value(void) { return 42; }\n")
    .write(
        "src/bin/probe/main.cpp",
        "#include <cstdio>\n#include <cstdlib>\nextern \"C\" int value();\nint main() { std::printf(\"%d %d %s %s %s\\n\", value(), PROFILE, std::getenv(\"EASYPP_TEST_ENV\"), std::getenv(\"EASYPP_BASE_ENV\"), std::getenv(\"EASYPP_SHELL_ENV\")); }\n",
    )
    .write(
        ".env",
        &format!(
            "CC='\"{}\" cc $@'\nCXX='\"{}\" c++ $@'\nCXXFLAGS=-DPROFILE=1\nEASYPP_TEST_ENV=default\nEASYPP_BASE_ENV=\"base # literal\" # comment\n",
            wrapper.display(),
            wrapper.display()
        ),
    )
    .write(
        "src/bin/profile.env",
        "export CXXFLAGS=\"-DPROFILE=2\"\nEASYPP_TEST_ENV='selected value'\n",
    );
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();

    let run = |args: &[&str]| {
        let output = Command::new(easypp())
            .args(args)
            .current_dir(p.dir.join("src/bin"))
            .env_remove("CC")
            .env_remove("CXX")
            .env_remove("CXXFLAGS")
            .env_remove("EASYPP_BASE_ENV")
            .env("EASYPP_TEST_ENV", "inherited")
            .env("EASYPP_SHELL_ENV", "shell-only")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
        text(&output)
    };
    let default = run(&["run", "--release", "--verbose"]);
    assert!(
        default.contains("42 1 default base # literal shell-only"),
        "{default}"
    );
    assert!(default.contains("zig wrapper c++ -std=c++2b"), "{default}");
    let selected = run(&["run", "--release", "--env", "profile.env"]);
    assert!(
        selected.contains("42 2 selected value base # literal shell-only"),
        "{selected}"
    );
    assert!(selected.contains("Compiling"), "{selected}");
}

#[test]
fn rejects_cached_depfiles_that_name_deleted_headers() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let p = Project::temporary("cached-depfile");
    p.write("src/bin/main.c", "int main(void) { return 0; }\n");
    // A cache hit can reproduce an old dependency list when renaming
    // an __has_include operand leaves the preprocessed text unchanged.
    p.write(
        "tools/ccache",
        r#"#!/bin/sh
set -eu
"$@"
while [ "$#" -gt 0 ]; do
    if [ "$1" = -MF ]; then
        printf 'main.o: src/bin/main.c deleted.h\n' > "$2"
        printf 'hit\n' >> tools/cache-calls
        exit 0
    fi
    shift
done
exit 3
"#,
    );
    let path = p.dir.join("tools");
    fs::set_permissions(path.join("ccache"), fs::Permissions::from_mode(0o755)).unwrap();
    for name in ["clang", "clang++", "ld"] {
        symlink(real_tool(name), path.join(name)).unwrap();
    }
    let build = || {
        let out = Command::new(easypp())
            .current_dir(&p.dir)
            .env("PATH", &path)
            .args(["build", "--release", "--explain"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    assert!(build().contains("Compiling"));
    assert_eq!(
        fs::read_to_string(p.dir.join("tools/cache-calls")).unwrap(),
        "hit\n"
    );
    let warm = build();
    assert!(!warm.contains("Compiling"), "{warm}");
}

/// A compiler name that points to the cache cannot bypass it. Recompile
/// once with the cache told to replace its entry.
#[test]
fn a_masqueraded_cache_recompiles_a_depfile_that_names_deleted_headers() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let p = Project::temporary("masquerade-depfile");
    p.write("src/bin/main.c", "int main(void) { return 0; }\n");
    p.write(
        "tools/ccache",
        r#"#!/bin/sh
set -eu
"$TEST_REAL_CC" "$@"
if [ "${CCACHE_RECACHE:-}" = 1 ]; then
    printf 'recache\n' >> tools/cache-calls
    exit 0
fi
while [ "$#" -gt 0 ]; do
    if [ "$1" = -MF ]; then
        printf 'main.o: src/bin/main.c deleted.h\n' > "$2"
        printf 'hit\n' >> tools/cache-calls
        exit 0
    fi
    shift
done
"#,
    );
    let path = p.dir.join("tools");
    fs::set_permissions(path.join("ccache"), fs::Permissions::from_mode(0o755)).unwrap();
    symlink("ccache", path.join("clang")).unwrap();
    symlink(real_tool("ld"), path.join("ld")).unwrap();
    let build = || {
        let out = Command::new(easypp())
            .current_dir(&p.dir)
            .env("PATH", &path)
            .env("CC", "clang")
            .env("TEST_REAL_CC", real_tool("clang"))
            .args(["build", "--release", "--explain"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    let first = build();
    assert!(
        first.contains("cached dependency no longer exists"),
        "{first}"
    );
    assert_eq!(
        fs::read_to_string(p.dir.join("tools/cache-calls")).unwrap(),
        "hit\nrecache\n"
    );
    let warm = build();
    assert!(!warm.contains("Compiling"), "{warm}");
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
        symlink(real_tool(name), path.join(name)).unwrap();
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
printf '%s %s %s %s\n' "$tool" "$1" "${CCACHE_NODIRECT:-unset}" "${SCCACHE_DIRECT:-unset}" >>cache-calls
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
        let flags = if name == "ccache" {
            "1 unset"
        } else {
            "unset 0"
        };
        expected.push_str(&format!("{name} clang {flags}\n{name} clang++ {flags}\n"));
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
    expected.push_str("sccache clang unset 0\n");
    assert_eq!(
        fs::read_to_string(p.dir.join("cache-calls")).unwrap(),
        expected
    );
}

/// A compiler-named cache symlink is not wrapped as a launcher, so the cache
/// runs as the compiler itself. It must still be told not to use the fast mode
/// that cannot see headers that became visible after an entry was stored.
#[test]
fn a_masqueraded_compiler_name_disables_the_cache_fast_modes() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let p = Project::temporary("cache-masquerade");
    p.write(
        "src/bin/probe/answer.c",
        "int answer(void) { return 42; }\n",
    );
    p.write(
        "src/bin/probe/main.cpp",
        "extern \"C\" int answer();\nint main() { return answer() != 42; }\n",
    );
    let tools = p.dir.join("tools");
    fs::create_dir(&tools).unwrap();
    let recorder = r#"#!/bin/sh
set -eu
printf '%s %s %s\n' "${0##*/}" "${CCACHE_NODIRECT:-unset}" "${SCCACHE_DIRECT:-unset}" >>cache-env
case "${0##*/}" in
    clang++) exec "$TEST_REAL_CXX" "$@" ;;
    *) exec "$TEST_REAL_CC" "$@" ;;
esac
"#;
    for name in ["ccache", "sccache"] {
        let tool = format!("tools/{name}");
        p.write(&tool, recorder);
        fs::set_permissions(p.dir.join(tool), fs::Permissions::from_mode(0o755)).unwrap();
    }
    symlink("ccache", tools.join("clang")).unwrap();
    symlink("sccache", tools.join("clang++")).unwrap();
    symlink(real_tool("ld"), tools.join("ld")).unwrap();

    let out = Command::new(easypp())
        .args(["build", "-j1"])
        .current_dir(&p.dir)
        .env("PATH", &tools)
        .env("TEST_REAL_CC", real_tool("clang"))
        .env("TEST_REAL_CXX", real_tool("clang++"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let environment = fs::read_to_string(p.dir.join("cache-env")).unwrap();
    assert!(environment.contains("clang 1 unset\n"), "{environment}");
    assert!(environment.contains("clang++ unset 0\n"), "{environment}");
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
    p.fails(&["build"]);
    assert_eq!(
        fs::read_to_string(p.dir.join("relocated/debug/obj/provided.txt")).unwrap(),
        "keep this file"
    );
}

#[test]
fn build_rejects_linked_object_directories() {
    use std::os::unix::fs::symlink;

    let p = Project::temporary("linked-object-directory");
    p.write("src/bin/main.c", "int main(void) { return 0; }\n");
    p.write("keep/main.c.o", "keep this file");
    fs::create_dir_all(p.dir.join("build/debug/obj")).unwrap();
    symlink(p.dir.join("keep"), p.dir.join("build/debug/obj/bin")).unwrap();

    let error = p.fails(&["build"]);
    assert!(error.contains("cannot prepare output directory"), "{error}");
    assert_eq!(
        fs::read_to_string(p.dir.join("keep/main.c.o")).unwrap(),
        "keep this file"
    );
}

#[test]
fn incremental_builds_match_clean_builds_after_project_edits() {
    if !have("python3") {
        return;
    }
    let warm = Project::temporary("incremental");
    let clean = Project::temporary("clean-reference");
    let edit = |path: &str, value: &str| {
        for p in [&warm, &clean] {
            if value.is_empty() {
                p.remove(path);
            } else {
                p.write(path, value);
            }
        }
    };
    let build = |p: &Project, profile: &str| {
        let out = Command::new(easypp())
            .current_dir(&p.dir)
            .args(["build", "--no-sanitize"])
            .args((profile == "release").then_some("--release"))
            .env("CCACHE_DISABLE", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        let bin = p.dir.join(format!("build/{profile}/bin"));
        let mut names: Vec<_> = fs::read_dir(&bin)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| !name.as_encoded_bytes().starts_with(b"."))
            .collect();
        names.sort();
        let run = Command::new(bin.join("app")).output().unwrap();
        assert!(run.status.success(), "{}", text(&run));
        (names, text(&run))
    };
    let check = |stage: &str, profile: &str, expected: i32| {
        if clean.exists("build") {
            clean.remove("build");
        }
        let reference = build(&clean, profile);
        assert_eq!(reference.1.trim(), expected.to_string(), "{stage}");
        assert_eq!(build(&warm, profile), reference, "{stage}");
    };

    let api = "src/libs/score/api.h";
    let detail = "src/libs/score/detail.h";
    let source = "src/libs/score/value.c";
    let implementation = "#include \"detail.h\"\nint value(void) { return PRIVATE + BONUS; }\n";
    edit(
        "src/bin/app.c",
        "#include <stdio.h>\n#include \"score/api.h\"\n#include \"level.h\"\nint main(void) { printf(\"%d\\n\", PUBLIC + value() + LEVEL); }\n",
    );
    edit(api, "int value(void);\n#define PUBLIC 1\n");
    edit(detail, "#define PRIVATE 2\n");
    edit(source, implementation);
    edit(".env", "CFLAGS=-DBONUS=3\n");
    edit("src/bin/level.txt", "4");
    edit(
        "easypp/generate.py",
        r##"from easypp import generate
@generate("src/bin/*.txt", "{stem}.h", component="src/bin/app.c")
def level(source, output):
    output.write_text("#define LEVEL " + source.read_text() + "\n")
"##,
    );
    check("baseline", "release", 10);
    edit(detail, "#define PRIVATE 7\n");
    check("private header", "release", 15);
    edit(api, "int value(void);\n#define PUBLIC 4\n");
    check("public header", "release", 18);
    edit("src/bin/level.txt", "9");
    check("generated header", "release", 23);
    edit(".env", "CFLAGS=-DBONUS=5\n");
    check("compiler flags", "release", 25);
    edit("src/bin/other.c", "int main(void) { return 0; }\n");
    check("added executable", "release", 25);
    edit(source, "");
    edit("src/libs/score/renamed.c", implementation);
    edit("src/bin/other.c", "");
    check(
        "renamed library source and removed executable",
        "release",
        25,
    );
    check("switch to debug", "debug", 25);
    edit(detail, "#define PRIVATE 9\n");
    check("debug edit", "debug", 27);
    check("return to release", "release", 27);

    let renamed = "src/libs/score/renamed.c";
    edit("src/libs/extra/extra.h", "int extra(void);\n");
    edit("src/libs/extra/extra.c", "int extra(void) { return 11; }\n");
    edit(
        renamed,
        "#include \"extra/extra.h\"\nint value(void) { return extra(); }\n",
    );
    check("new library dependency", "release", 24);
    edit(renamed, "#error broken build\n");
    warm.fails(&["build", "--no-sanitize", "--release"]);
    edit(renamed, implementation);
    check("recover and drop dependency", "release", 27);
    if have("gcc") && have("g++") {
        edit(".env", "CC=gcc\nCXX=g++\nCFLAGS=-DBONUS=7\n");
        check("switch compiler", "release", 29);
    }
}

#[test]
fn build_explains_real_rebuilds_without_exposing_flag_values() {
    let p = Project::temporary("explain");
    let header = "src/bin/detail.h";
    p.write(
        "src/bin/app.c",
        "#include \"detail.h\"\nint main(void) { return VALUE; }\n",
    )
    .write(header, "#define VALUE 0\n");
    let build = || p.ok(&["build", "--release", "--explain"]);
    assert!(!p.ok(&["build", "--release"]).contains("Rebuilding"));
    assert!(!build().contains("Rebuilding"));
    p.write(header, "#define VALUE 1\n");
    let edited = build();
    assert!(edited.contains("newer input src/bin/detail.h"), "{edited}");
    assert!(edited.contains("bin/app (newer input"), "{edited}");
    p.remove("build/release/bin/app");
    assert!(build().contains("missing or inaccessible output"));
    p.write(
        "easypp.conf",
        "[[compile]]\npath = 'src/bin/app.c'\nflags = ['-DCONFIG=12345']\n",
    );
    let changed = build();
    assert!(
        changed.contains("command changed") && !changed.contains("12345"),
        "{changed}"
    );
    p.write(".env", "CFLAGS=-DSECRET=67890\n");
    let changed = build();
    assert!(
        changed.contains("build environment changed: CFLAGS") && !changed.contains("67890"),
        "{changed}"
    );
    assert!(!build().contains("Rebuilding"));
}

#[test]
fn replacing_a_compiler_behind_a_cache_symlink_invalidates_objects() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let p = Project::temporary("cached-driver");
    p.write(
        "src/bin/main.c",
        "#include <stdio.h>\nint main(void) { printf(\"%d\\n\", VALUE); }\n",
    );
    // Model ccache's compiler lookup without depending on an installed daemon.
    // CCACHE_PATH selects the compiler only. The compiler keeps the caller's
    // PATH, where some drivers look for the linker.
    p.write(
        "cache/ccache",
        r#"#!/bin/sh
compiler=$(PATH="${CCACHE_PATH:-${PATH#*:}}"; command -v clang) || exit 1
exec "$compiler" "$@"
"#,
    );
    let executable = |path: &str| {
        fs::set_permissions(p.dir.join(path), fs::Permissions::from_mode(0o755)).unwrap();
    };
    executable("cache/ccache");
    symlink("ccache", p.dir.join("cache/clang")).unwrap();
    let compiler = |name, value| {
        p.write(
            name,
            &format!("#!/bin/sh\nexec \"$REAL_CLANG\" -DVALUE={value} \"$@\"\n"),
        );
        executable(name);
    };
    let path = std::env::join_paths(
        [p.dir.join("cache"), p.dir.join("driver")]
            .into_iter()
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let run = |alternate| {
        let mut cmd = Command::new(easypp());
        cmd.env_remove("CCACHE_PATH");
        if alternate {
            cmd.env("CCACHE_PATH", p.dir.join("alternate"));
        }
        let out = cmd
            .current_dir(&p.dir)
            .env("CC", "clang")
            .env("REAL_CLANG", real_tool("clang"))
            .env("PATH", &path)
            .args(["run", "--release"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        out
    };
    compiler("driver/clang", 11);
    assert_eq!(run(false).stdout, b"11\n");
    assert!(!text(&run(false)).contains("Compiling"));
    compiler("driver/clang", 42);
    assert_eq!(run(false).stdout, b"42\n");
    compiler("alternate/clang", 73);
    assert_eq!(run(true).stdout, b"73\n");
    assert!(!text(&run(true)).contains("Compiling"));
}

#[test]
fn replacing_the_compiler_during_a_build_invalidates_its_object() {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::temporary("compiler-upgrade");
    p.write(
        "src/bin/app.c",
        "#include <stdio.h>\nint main(void){printf(\"value=%d\\n\",VALUE);}\n",
    )
    .write(
        "tools/clang",
        r#"#!/bin/sh
clang -DVALUE=11 "$@" || exit 1
case " $* " in
    *" -c src/bin/app.c "*) mv tools/new tools/clang ;;
esac
"#,
    )
    .write("tools/new", "#!/bin/sh\nexec clang -DVALUE=42 \"$@\"\n");
    for name in ["tools/clang", "tools/new"] {
        fs::set_permissions(p.dir.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let run = || {
        let out = Command::new(easypp())
            .current_dir(&p.dir)
            .args(["run", "--release"])
            .env("CC", p.dir.join("tools/clang"))
            .env("CCACHE_DISABLE", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    assert!(run().contains("value=11"));
    assert!(!p.exists("tools/new"));
    let rebuilt = run();
    assert!(
        rebuilt.contains("value=42") && rebuilt.contains("Compiling"),
        "{rebuilt}"
    );
    assert!(!run().contains("Compiling"));
}

#[test]
fn response_files_invalidate_compiles_links_and_frozen_reports() {
    let p = Project::temporary("response-files");
    p.write(
        "src/bin/app.c",
        "#include <stdio.h>\nint main(void){printf(\"value=%d\\n\",VALUE + BONUS);}\n",
    )
    .write("flags.rsp", "@'nested flags.rsp'\n")
    .write("nested flags.rsp", "-DVALUE=11\n")
    .write("preprocessor.rsp", "-DBONUS=0\n")
    .write("link.rsp", "--build-id=sha1\n");
    let invoke = |args: &[&str]| {
        Command::new(easypp())
            .current_dir(&p.dir)
            .env("CFLAGS", "@flags.rsp -Wp,@preprocessor.rsp")
            .env("LDFLAGS", "-Wl,@link.rsp")
            .env("CCACHE_DISABLE", "1")
            .args(args)
            .output()
            .unwrap()
    };
    let run = || {
        let out = invoke(&["run", "--release"]);
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    assert!(run().contains("value=11"));
    assert!(!run().contains("Compiling"));
    p.write("nested flags.rsp", "-DVALUE=42\n");
    let changed = run();
    assert!(changed.contains("value=42"), "{changed}");
    assert!(!run().contains("Compiling"));
    p.write("link.rsp", "--build-id=none\n");
    let relink = run();
    assert!(
        relink.contains("Linking") && !relink.contains("Compiling"),
        "{relink}"
    );
    assert!(!run().contains("Linking"));
    let out = invoke(&["build", "--release", "--report"]);
    assert!(out.status.success(), "{}", text(&out));
    let report = "build/release/build-report.json";
    assert!(
        !fs::read_to_string(p.dir.join(report))
            .unwrap()
            .contains("-DVALUE=")
    );
    let frozen = || invoke(&["build", "--release", "--frozen", report]);
    assert!(frozen().status.success());
    p.write("preprocessor.rsp", "-DBONUS=5\n");
    let forwarded = frozen();
    assert!(
        !forwarded.status.success() && text(&forwarded).contains("response_files"),
        "{}",
        text(&forwarded)
    );
    let changed = run();
    assert!(changed.contains("value=47"), "{changed}");
    assert!(!run().contains("Compiling"));
    p.write("preprocessor.rsp", "-DBONUS=0\n");
    assert!(frozen().status.success());
    p.write("nested flags.rsp", "-DVALUE=73\n");
    let changed = frozen();
    assert!(
        !changed.status.success() && text(&changed).contains("response_files"),
        "{}",
        text(&changed)
    );
    p.remove("flags.rsp");
    assert!(!invoke(&["build", "--release"]).status.success());
}
