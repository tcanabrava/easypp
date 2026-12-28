use super::support::*;

/// Two libraries with the same function, and one that needs a package.
fn project(name: &str) -> Project {
    let p = Project::temporary(name);
    for (library, value) in [("ui_one", 1), ("ui_two", 2)] {
        p.write(&format!("src/libs/{library}/ui.h"), "int ui();\n")
            .write(
                &format!("src/libs/{library}/ui.cpp"),
                &format!("#include \"ui.h\"\nint ui() {{ return {value}; }}\n"),
            );
    }
    p.write(
        "easypp.conf",
        "[options]\nui = ['one', 'two']\nextra = { define = 'OUR_EXTRA' }\n",
    )
    .write("sdk/extra.h", "#define EXTRA 40\n")
    .write(
        "sdk/extra.pc",
        "Name: extra\nDescription: fixture\nVersion: 1\nCflags: -I${pcfiledir}\n",
    )
    .write(
        "src/bin/app.cpp",
        "#include <cstdio>\n\
         #ifdef WITH_UI_TWO\n#include \"ui_two/ui.h\"\n#else\n#include \"ui_one/ui.h\"\n#endif\n\
         #if OUR_EXTRA\n#include <extra.h>\n#else\n#define EXTRA 0\n#endif\n\
         int main() { std::printf(\"value %d\\n\", ui() + EXTRA); }\n",
    );
    p
}

fn easypp_in(p: &Project, args: &[&str]) -> (bool, String) {
    let out = Command::new(easypp())
        .args(args)
        .current_dir(&p.dir)
        .env("PKG_CONFIG_LIBDIR", p.dir.join("sdk"))
        .env_remove("PKG_CONFIG_PATH")
        .output()
        .unwrap();
    (out.status.success(), text(&out))
}

#[test]
fn an_option_selects_libraries_and_packages() {
    let p = project("options-select");
    // Going back and forth also checks that saved scans follow the options.
    for (args, value, changed) in [
        (&["run"][..], 1, None),
        (&["run", "--with", "ui=two"], 2, Some("Options ui=two")),
        (&["run"], 1, None),
        (
            &["--with", "ui=two,extra", "run"],
            42,
            Some("Options extra, ui=two"),
        ),
        (
            &["run", "--with", "extra", "--with", "ui=one"],
            41,
            Some("Options extra\n"),
        ),
        (&["run", "--no-cache"], 1, None),
    ] {
        let (ok, out) = easypp_in(&p, args);
        assert!(ok, "{args:?}: {out}");
        assert!(out.contains(&format!("value {value}\n")), "{args:?}: {out}");
        match changed {
            Some(changed) => assert!(out.contains(changed), "{args:?}: {out}"),
            None => assert!(!out.contains("Options"), "{args:?}: {out}"),
        }
    }
    let info = |args: &[&str]| {
        let (ok, out) = easypp_in(&p, args);
        assert!(ok, "{out}");
        let start = out.find("executables:").expect("info lists executables");
        out[start..].to_owned()
    };
    let one = info(&["info"]);
    assert!(
        one.contains("ui_one") && !one.contains("ui_two") && !one.contains("extra"),
        "{one}"
    );
    let two = info(&["info", "--with", "ui=two,extra"]);
    assert!(
        two.contains("ui_two") && !two.contains("ui_one") && two.contains("extra"),
        "{two}"
    );
}

/// A library can include a different package for each choice in its header.
#[test]
fn an_option_reaches_libraries_and_tests() {
    let p = project("options-library");
    p.write("easypp.conf", "[options.db]\ndefault = 'none'\nchoices.none = {}\n\
             choices.lite = { define = 'DB=1' }\nchoices.big = { define = 'DB=2' }\n")
        .write(
            "src/libs/store/store.h",
            "#pragma once\n#if DB == 2\n#include <extra.h>\n#elif DB == 1\n#define EXTRA 1\n#else\n#define EXTRA 0\n#endif\nint store();\n",
        )
        .write(
            "src/libs/store/store.c",
            "#include \"store.h\"\nint store() { return EXTRA; }\n",
        )
        .write(
            "src/tests/store.c",
            "#include \"store/store.h\"\n#include <stdlib.h>\n\
             int main(void) { return store() != EXTRA || EXTRA != atoi(getenv(\"EXPECTED\")); }\n",
        );
    p.remove("src/bin/app.cpp");
    for (args, expected, package) in [
        (&["test"][..], "0", false),
        (&["test", "--with", "db=lite"], "1", false),
        (&["test", "--with", "db=big"], "40", true),
    ] {
        let out = Command::new(easypp())
            .args(args)
            .current_dir(&p.dir)
            .env("PKG_CONFIG_LIBDIR", p.dir.join("sdk"))
            .env_remove("PKG_CONFIG_PATH")
            .env("EXPECTED", expected)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        let flags = fs::read_to_string(p.dir.join("compile_commands.json")).unwrap();
        assert_eq!(flags.contains("/sdk"), package, "{args:?}: {flags}");
    }
}

#[test]
fn the_state_of_an_option_cannot_be_ambiguous() {
    let p = project("options-clash");
    for (rule, name) in [
        ("-DOUR_EXTRA", "OUR_EXTRA"),
        ("-UWITH_UI_TWO", "WITH_UI_TWO"),
        ("--define-macro=WITH_UI_ONE=0", "WITH_UI_ONE"),
    ] {
        p.write(
            "easypp.conf",
            &format!(
                "[options]\nui = ['one', 'two']\nextra = {{ define = 'OUR_EXTRA' }}\n\
                 [[compile]]\npath = 'src/bin'\nflags = ['{rule}']\n"
            ),
        );
        let (ok, out) = easypp_in(&p, &["build"]);
        assert!(!ok, "{out}");
        assert!(
            out.contains(&format!("[[compile]] in easypp.conf sets {name}")),
            "{out}"
        );
    }
    let p = project("options-errors");
    for (args, expected) in [
        (
            &["build", "--with", "exta"][..],
            "This project has: extra, ui",
        ),
        (
            &["build", "--with", "ui"],
            "Use --with ui=one or --with ui=two",
        ),
        (&["test", "--list", "--with", "no"], "there is no option"),
        (
            &["fmt", "--with", "extra"],
            "--with does not apply to easypp fmt",
        ),
        (
            &["--with", "extra", "build", "--with", "ui=two"],
            "cannot be used multiple times",
        ),
    ] {
        let (ok, out) = easypp_in(&p, args);
        assert!(!ok, "{args:?}: {out}");
        assert!(out.contains(expected), "{args:?}: {out}");
    }
    let out = Command::new(easypp())
        .arg("build")
        .current_dir(&p.dir)
        .env("CPPFLAGS", "-DOUR_EXTRA=1")
        .output()
        .unwrap();
    assert!(text(&out).contains("sets OUR_EXTRA"), "{}", text(&out));

    p.write("easypp.conf", "[options]\nextra = 'true'\n");
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(
        !ok && out.contains("easypp.conf: options.extra: expected true, false"),
        "{out}"
    );
}

/// The CMake export has the selection that it was written with.
#[test]
fn a_cmake_export_keeps_the_selection() {
    if !have("cmake") || !have("ninja") {
        return;
    }
    let p = project("options-cmake");
    let (ok, out) = easypp_in(&p, &["export-cmake", "--with", "ui=two,extra"]);
    assert!(ok, "{out}");
    let run = |program: &str, args: &[&str]| {
        let out = Command::new(program)
            .args(args)
            .current_dir(&p.dir)
            .env("PKG_CONFIG_LIBDIR", p.dir.join("sdk"))
            .env_remove("PKG_CONFIG_PATH")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    run("cmake", &["-S", ".", "-B", "out", "-G", "Ninja"]);
    run("cmake", &["--build", "out"]);
    let app = p.dir.join("out/app");
    assert!(app.is_file(), "the export builds the program");
    assert!(run(app.to_str().unwrap(), &[]).contains("value 42\n"));
}
