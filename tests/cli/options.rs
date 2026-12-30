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

/// A program with its own chain of libraries. They need a header that is not
/// installed, so building any of them fails.
fn gui_project(name: &str, options: &str) -> Project {
    let p = Project::temporary(name);
    p.write("easypp.conf", options)
        .write(
            "src/bin/app.cpp",
            "#include \"theme/theme.h\"\nint main() { return theme(); }\n",
        )
        .write(
            "src/bin/viewer/main.cpp",
            "#include \"widgets/widgets.h\"\nint main() { return widgets(); }\n",
        );
    for (library, uses) in [
        (
            "widgets",
            "#include \"charts/charts.h\"\n#include \"theme/theme.h\"\n",
        ),
        (
            "charts",
            "#include \"base/base.h\"\n#include <no_such_toolkit.h>\n",
        ),
        ("theme", ""),
        ("standalone", "#include \"base/base.h\"\n"),
        ("base", ""),
    ] {
        p.write(
            &format!("src/libs/{library}/{library}.h"),
            &format!("int {library}();\n"),
        )
        .write(
            &format!("src/libs/{library}/{library}.cpp"),
            &format!("#include \"{library}.h\"\n{uses}int {library}() {{ return 0; }}\n"),
        );
    }
    p
}

const GUI: &str = "[options]\ngui = { paths = ['src/bin/viewer', 'src/tests/gui_*'] }\n";

#[test]
fn what_only_a_switched_off_program_uses_is_left_out() {
    let p = gui_project("options-paths", GUI);
    p.write(
        "src/tests/gui_view.cpp",
        "#include \"widgets/widgets.h\"\nint main() { return widgets(); }\n",
    )
    .write(
        "src/tests/theme.cpp",
        "#include \"theme/theme.h\"\nint main() { return theme(); }\n",
    );
    // widgets and charts go with the viewer. The app still uses theme, and
    // nothing says that the standalone library and its base are unwanted.
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(ok, "{out}");
    assert!(
        out.contains(
            "Skipped src/bin/viewer, src/tests/gui_*, src/libs/charts, src/libs/widgets (options)"
        ),
        "{out}"
    );
    assert!(p.exists("build/debug/lib/libtheme.a") && p.exists("build/debug/lib/libbase.a"));
    assert!(!p.exists("build/debug/lib/libwidgets.a"));

    let (ok, out) = easypp_in(&p, &["test"]);
    assert!(ok && out.contains("1 passed"), "{out}");
    let (ok, out) = easypp_in(&p, &["test", "--list"]);
    assert!(
        ok && out.contains("theme") && !out.contains("gui_view"),
        "{out}"
    );
    let (ok, out) = easypp_in(&p, &["test", "--list", "--with", "gui"]);
    assert!(ok && out.contains("gui_view"), "{out}");

    // One program is left, so it needs no name.
    let (ok, out) = easypp_in(&p, &["run"]);
    assert!(ok, "{out}");
    let (ok, out) = easypp_in(&p, &["run", "viewer"]);
    assert!(!ok, "{out}");
    assert!(
        out.contains(
            "'viewer' belongs to option \"gui\", which is off. Use: easypp run viewer --with gui"
        ),
        "{out}"
    );

    let (ok, out) = easypp_in(&p, &["build", "--with", "gui"]);
    assert!(
        !ok && out.contains("no_such_toolkit.h") && !out.contains("Skipped"),
        "{out}"
    );
    p.write("src/libs/charts/charts.cpp", "int charts() { return 0; }\n");
    let (ok, out) = easypp_in(&p, &["run", "viewer", "--with", "gui"]);
    assert!(ok, "{out}");
}

#[test]
fn active_code_cannot_use_a_switched_off_folder() {
    let p = gui_project(
        "options-unavailable",
        "[options]\ngui = { paths = ['src/bin/viewer', 'src/libs/widgets'] }\n",
    );
    p.write(
        "src/tests/view.cpp",
        "#include \"widgets/widgets.h\"\nint main() { return widgets(); }\n",
    );
    let expected = "src/tests/view.cpp includes widgets/widgets.h, but src/libs/widgets belongs to option \"gui\", which is off. Turn it on with --with gui, or add the test to the paths";
    for command in ["build", "test"] {
        let (ok, out) = easypp_in(&p, &[command]);
        assert!(!ok && out.contains(expected), "{out}");
    }
    // Another program does not need the test.
    let (ok, out) = easypp_in(&p, &["run"]);
    assert!(ok, "{out}");

    p.remove("src/tests/view.cpp");
    p.write(
        "src/bin/app.cpp",
        "#ifdef WITH_GUI\n#include \"widgets/widgets.h\"\n#endif\nint main() { return 0; }\n",
    );
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(ok, "{out}");
    p.write(
        "src/bin/app.cpp",
        "#include \"widgets/widgets.h\"\nint main() { return 0; }\n",
    );
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(
        !ok && out.contains("include it only while the option is on"),
        "{out}"
    );
}

/// easypp leaves out a library only when an option explains why.
#[test]
fn libraries_without_a_switched_off_user_are_still_built() {
    let built = |p: &Project, library: &str| {
        let (ok, out) = easypp_in(p, &["build", "--release"]);
        assert!(ok, "{out}");
        p.exists(&format!("build/release/lib/lib{library}.a"))
    };
    for (name, options, app) in [
        (
            "platform",
            "x = false",
            "#ifdef _WIN32\n#include \"lib/lib.h\"\n#endif\n",
        ),
        (
            "undeclared",
            "x = false",
            "#ifdef HAVE_LIB\n#include \"lib/lib.h\"\n#endif\n",
        ),
        (
            "macro",
            "x = false",
            "#ifdef WITH_X\n#include \"lib/lib.h\"\n#endif\n#define L \"lib/lib.h\"\n#include L\n",
        ),
    ] {
        let p = Project::temporary(&format!("options-kept-{name}"));
        p.write("easypp.conf", &format!("[options]\n{options}\n"))
            .write("src/libs/lib/lib.h", "#define LIB 1\n")
            .write("src/libs/lib/lib.c", "int lib(void) { return 1; }\n")
            .write("src/bin/app.cpp", &format!("{app}int main() {{}}\n"));
        assert!(built(&p, "lib"), "{name}");
    }
    // A vendored library follows the same rule, and `exclude` does not count
    // as switched off.
    let p = Project::temporary("options-kept-vendor");
    p.write(
        "easypp.conf",
        "exclude = ['src/bin/old.cpp']\n[options]\nzip = false\n",
    )
    .write("src/thirdparty/zip/zip.h", "int zip(void);\n")
    .write(
        "src/thirdparty/zip/zip.c",
        "#include \"zip.h\"\nint zip(void) { return 0; }\n",
    )
    .write("src/libs/kept/kept.h", "int kept();\n")
    .write(
        "src/libs/kept/kept.cpp",
        "#include \"kept.h\"\nint kept() { return 0; }\n",
    )
    .write(
        "src/bin/old.cpp",
        "#include \"kept/kept.h\"\nint main() { return kept(); }\n",
    )
    .write(
        "src/bin/app.c",
        "#if WITH_ZIP\n#include <zip.h>\n#endif\nint main(void) { return 0; }\n",
    );
    assert!(built(&p, "kept"));
    assert!(!p.exists("build/release/lib/libzip.a"));
    let (ok, out) = easypp_in(&p, &["build", "--release", "--with", "zip"]);
    assert!(ok, "{out}");
    assert!(p.exists("build/release/lib/libzip.a"));
}

/// Two libraries with the same function. Only the first can be compiled.
fn backends(name: &str, conf: &str, app: &str) -> Project {
    let p = Project::temporary(name);
    p.write("easypp.conf", conf).write("src/bin/app.cpp", app);
    for (library, broken) in [("ui_one", ""), ("ui_two", "#include <no_such_toolkit.h>\n")] {
        p.write(&format!("src/libs/{library}/ui.h"), "int ui();\n")
            .write(
                &format!("src/libs/{library}/ui.cpp"),
                &format!("#include \"ui.h\"\n{broken}int ui() {{ return 0; }}\n"),
            );
    }
    p
}

const CHOICES: &str = "[options]\nui = ['one', 'two']\n";
/// The value of the macro is the name of the library.
const WORDS: &str = "[options.ui]\ndefault = 'one'\n\
    choices.one = { define = 'BACKEND=ui_one' }\nchoices.two = { define = 'BACKEND=ui_two' }\n";
const COMPOSED: &str =
    "#define TEXT(x) #x\n#define HEADER(dir) TEXT(dir/ui.h)\n#include HEADER(BACKEND)\n";

#[test]
fn a_macro_can_name_the_header_of_the_selected_library() {
    let flag = format!("{CHOICES}[[compile]]\npath = 'src'\nflags = ['-DTWO=\"ui_two/ui.h\"']\n");
    for (name, conf, include) in [
        (
            "defined",
            CHOICES,
            "#ifdef WITH_UI_ONE\n#define UI \"ui_one/ui.h\"\n#else\n#define UI \"ui_two/ui.h\"\n#endif\n#include UI\n",
        ),
        (
            "flag",
            &flag,
            "#ifdef WITH_UI_ONE\n#define UI \"ui_one/ui.h\"\n#else\n#define UI TWO\n#endif\n#include UI\n",
        ),
        ("composed", WORDS, COMPOSED),
    ] {
        let app = format!("{include}int main() {{ return ui(); }}\n");
        let p = backends(&format!("options-macro-{name}"), conf, &app);
        let (ok, out) = easypp_in(&p, &["build"]);
        assert!(
            ok && out.contains("Skipped src/libs/ui_two (options)"),
            "{name}: {out}"
        );
        let (ok, out) = easypp_in(&p, &["run"]);
        assert!(ok, "{name}: {out}");
        let (ok, out) = easypp_in(&p, &["build", "--with", "ui=two"]);
        assert!(!ok && out.contains("no_such_toolkit.h"), "{name}: {out}");
        assert!(
            out.contains("Skipped src/libs/ui_one (options)"),
            "{name}: {out}"
        );
    }

    // A program that is switched off can give the macro another value.
    let p = backends(
        "options-macro-other",
        "[options]\nviewer = { paths = ['src/bin/viewer.cpp', 'src/libs/ui_two'] }\n",
        "#define UI \"ui_one/ui.h\"\n#include UI\nint main() { return ui(); }\n",
    );
    p.write(
        "src/bin/viewer.cpp",
        "#define UI \"ui_two/ui.h\"\n#include UI\nint main() { return ui(); }\n",
    );
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(ok, "{out}");

    // The compiler has no answer for a source that does not compile.
    let p = backends(
        "options-macro-unknown",
        WORDS,
        &format!("{COMPOSED}#error broken\n"),
    );
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(
        !ok && out.contains("broken") && !out.contains("Skipped"),
        "{out}"
    );
}

fn easypp_clang(p: &Project, args: &[&str]) -> (bool, String) {
    let out = Command::new(easypp())
        .args(args)
        .current_dir(&p.dir)
        .env("CC", "clang")
        .env("CXX", "clang++")
        .output()
        .unwrap();
    (out.status.success(), text(&out))
}

#[test]
fn imports_select_libraries_like_includes() {
    if !have("clang++") || !have("clang-scan-deps") {
        return;
    }
    let p = Project::temporary("options-import");
    p.write("easypp.conf", "[options]\nscores = false\n")
        .write("src/libs/score/score.cppm", "export module score;\nimport table;\nexport int score() { return table(); }\n")
        .write("src/libs/table/table.cppm", "export module table;\nexport int table() { return 0; }\n")
        .write("src/libs/names/names.cppm", "export module names;\nexport int names() { return 0; }\n")
        .write("src/libs/units/units.h", "inline int units() { return 0; }\n")
        .write(
            "src/bin/app.cpp",
            "#ifdef WITH_SCORES\nimport score;\nimport \"units/units.h\";\n#endif\nimport names;\nint main() { return names(); }\n",
        );
    let (ok, out) = easypp_clang(&p, &["build"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("Skipped src/libs/score, src/libs/table, src/libs/units (options)"),
        "{out}"
    );
    let (ok, out) = easypp_clang(&p, &["build", "--with", "scores"]);
    assert!(ok && !out.contains("Skipped"), "{out}");

    p.write(
        "easypp.conf",
        "[options]\nscores = { paths = ['src/libs/names'] }\n",
    );
    let (ok, out) = easypp_clang(&p, &["build"]);
    let expected = "src/bin/app.cpp imports names, but src/libs/names belongs to option \"scores\", which is off. Turn it on with --with scores, or import it only while the option is on";
    assert!(!ok && out.contains(expected), "{out}");
}

const GENERATOR: &str = r##"import json, sys
from pathlib import Path
from easypp import options
if sys.argv[1] == "plan":
    jobs = [dict(name="app", component="src/bin/app", outputs=["ui.inc"])]
    if options["ui"] == "two":
        jobs.append(dict(name="two", component="src/libs/ui_two", outputs=["made.h"]))
    print(json.dumps(dict(jobs=jobs, plan_inputs=[])))
elif sys.argv[2] == "app":
    header = "ui_" + options["ui"] + "/ui.h"
    (Path(sys.argv[3]) / "ui.inc").write_text(
        f'#include "{header}"\n#define LOUD {int(options["loud"])}\n')
else:
    sys.exit("the generator for two ran")
"##;

#[test]
fn a_generator_sees_the_options_and_its_code_selects_libraries() {
    if !have("python3") {
        return;
    }
    let p = backends("options-generator", &format!("{CHOICES}loud = false\n"), "");
    p.remove("src/bin/app.cpp");
    p.write("easypp/generate.py", GENERATOR).write(
        "src/bin/app/main.cpp",
        "#ifdef WITH_UI_TWO\n#include \"ui_two/ui.h\"\n#endif\n#ifdef WITH_LOUD\n#include \"ui_one/ui.h\"\n#endif\n#include \"ui.inc\"\nint main() { return LOUD ? 7 : ui(); }\n",
    );
    // In this selection, only the generated file includes the first library.
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(
        ok && out.contains("Skipped src/libs/ui_two (options)"),
        "{out}"
    );
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(ok && !out.contains("Generating"), "{out}");
    // Another selection plans and runs the jobs again.
    let status = |args: &[&str]| {
        let mut command = Command::new(easypp());
        command
            .args(args)
            .current_dir(&p.dir)
            .output()
            .unwrap()
            .status
            .code()
    };
    assert_eq!(status(&["run", "--with", "loud"]), Some(7));
    assert_eq!(status(&["run"]), Some(0));
    let (ok, out) = easypp_in(&p, &["build", "--with", "ui=two"]);
    assert!(!ok && out.contains("the generator for two ran"), "{out}");

    if have("cmake") && have("ninja") {
        let (ok, out) = easypp_in(&p, &["export-cmake", "--with", "loud"]);
        assert!(ok, "{out}");
        for args in [
            &["-S", ".", "-B", "out", "-G", "Ninja"][..],
            &["--build", "out"],
        ] {
            let output = Command::new("cmake")
                .args(args)
                .current_dir(&p.dir)
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", text(&output));
        }
        let app = Command::new(p.dir.join("out/app")).status().unwrap();
        assert_eq!(app.code(), Some(7));
    }

    p.write(
        "easypp/generate.py",
        &GENERATOR.replace("options[\"ui\"]", "options[\"gui\"]"),
    );
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(
        !ok && out.contains("easypp.conf has no option 'gui'. It declares: loud, ui"),
        "{out}"
    );
}

#[test]
fn decorated_generators_can_depend_on_an_option() {
    if !have("python3") {
        return;
    }
    let p = Project::temporary("options-decorated");
    p.write("easypp.conf", CHOICES)
        .write("src/bin/app/value.txt", "7")
        .write(
            "src/bin/app/main.c",
            "int main(void) {\n#ifdef WITH_UI_TWO\nreturn\n#include \"value.inc\"\n;\n#endif\nreturn 0; }\n",
        )
        .write(
            "easypp/generate.py",
            r#"from easypp import generate, options

if options["ui"] == "two":
    @generate("src/bin/app/*.txt", "{stem}.inc")
    def value(source, output):
        output.write_text(source.read_text())
"#,
        );
    // The first selection has no jobs at all.
    for (args, code) in [
        (&["run"][..], 0),
        (&["run", "--with", "ui=two"], 7),
        (&["run"], 0),
    ] {
        let mut command = Command::new(easypp());
        let out = command.args(args).current_dir(&p.dir).output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{}", text(&out));
    }
}

#[test]
fn a_missing_path_of_an_option_is_reported() {
    let p = Project::temporary("options-missing-path");
    p.write(
        "easypp.conf",
        "[options]\nx = { paths = ['src/bin/missing', 'src/tests/none_*'] }\n",
    )
    .write("src/bin/app.c", "int main(void) { return 0; }\n");
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("src/bin/missing in the paths of an option does not exist"),
        "{out}"
    );
    assert!(!out.contains("none_* in the paths"), "{out}");
}

#[test]
fn a_saved_value_applies_until_it_is_reset() {
    let p = project("options-saved");
    let conf = "[options]\nui = ['one', 'two']\nextra = { define = 'OUR_EXTRA', about = 'Adds forty' }\n\
                [environment.lab]\n";
    p.write("easypp.conf", conf);
    let run = |args: &[&str], value: u32, message: &str| {
        let (ok, out) = easypp_in(&p, args);
        assert!(ok, "{args:?}: {out}");
        assert!(out.contains(&format!("value {value}\n")), "{args:?}: {out}");
        assert!(out.contains(message), "{args:?}: {out}");
    };
    let options = |args: &[&str], expected: &str| {
        let (_, out) = easypp_in(&p, &[&["options"], args].concat());
        assert!(out.contains(expected), "{args:?}: {out}");
        out
    };
    options(&["ui", "two"], "Saved ui = two");
    options(&["extra", "on"], "Saved extra = on");
    run(&["run"], 42, "Options extra (saved), ui=two (saved)");
    // The saved values do not depend on the discovery cache or the profile.
    run(&["run", "--no-cache", "--release"], 42, "ui=two (saved)");
    run(&["run", "--with", "ui=one"], 41, "Options extra (saved)\n");
    run(
        &["run", "--without", "extra"],
        2,
        "Options ui=two (saved)\n",
    );
    for (command, expected) in [
        ("info", "options: extra (saved), ui=two (saved)\n"),
        ("export-cmake", "Options extra (saved), ui=two (saved)\n"),
    ] {
        let (ok, out) = easypp_in(&p, &[command]);
        assert!(ok && out.contains(expected), "{out}");
    }
    let list = options(
        &[],
        "extra  on   Adds forty (saved, the default is off)\n  ui     two  [one, two] (saved, the default is one)",
    );
    assert!(!list.contains("warning"), "{list}");
    options(
        &["--without", "extra"],
        "extra  off  Adds forty (from the command line, the default is off)",
    );

    // Each environment has its own values.
    options(&["--environment", "lab"], "ui     one  [one, two]\n");
    options(
        &["ui", "two", "--environment", "lab"],
        "Saved ui = two in environment lab",
    );
    options(&["ui", "default"], "Reset ui to its default, one");
    run(&["run"], 41, "Options extra (saved)\n");
    options(&["--environment", "lab"], "ui     two  [one, two] (saved");

    // Cleaning one linkage keeps the values, and cleaning everything says that
    // the next build uses the defaults.
    let (ok, out) = easypp_in(&p, &["clean", "--linkage", "static"]);
    assert!(ok && !out.contains("Reset"), "{out}");
    run(&["run"], 41, "Options extra (saved)\n");
    let (ok, out) = easypp_in(&p, &["clean"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("Reset the saved options\n")
            && out.contains("Reset the saved options of environment lab"),
        "{out}"
    );
    run(&["run"], 1, "");
    options(&["extra", "on"], "Saved extra = on");
    options(&["extra", "off"], "Reset extra to its default, off");
    assert!(!p.exists("build/options.toml"));
}

#[test]
fn mistakes_with_saved_values_are_explained() {
    let p = project("options-saved-mistakes");
    for (args, expected) in [
        (
            &["ui", "three"][..],
            "option \"ui\" cannot be \"three\". Use one, two or default",
        ),
        (
            &["extra", "yes"],
            "option \"extra\" cannot be \"yes\". Use on, off or default",
        ),
        (
            &["ssl", "on"],
            "there is no option \"ssl\". This project has: extra, ui",
        ),
        (&["ssl"], "there is no option \"ssl\""),
        (
            &["ui", "two", "--with", "extra"],
            "--with and --without apply to one command",
        ),
    ] {
        let (ok, out) = easypp_in(&p, &[&["options"], args].concat());
        assert!(!ok && out.contains(expected), "{args:?}: {out}");
    }
    assert!(!p.exists("build/options.toml"));

    // The choice disappears, for example on another branch.
    let (ok, out) = easypp_in(&p, &["options", "ui", "two"]);
    assert!(ok, "{out}");
    p.write(
        "easypp.conf",
        "[options]\nui = ['one', 'zero']\nextra = { define = 'OUR_EXTRA' }\n",
    );
    let expected = "the saved value two of option \"ui\" no longer exists, so one is used";
    for command in ["run", "options"] {
        let (ok, out) = easypp_in(&p, &[command]);
        assert!(ok && out.contains(expected), "{out}");
    }
    // An option that this branch does not have keeps its value.
    p.write(
        "easypp.conf",
        "[options]\nextra = { define = 'OUR_EXTRA' }\n",
    );
    for args in [
        &["options", "extra", "on"][..],
        &["options", "extra", "off"],
    ] {
        let (ok, out) = easypp_in(&p, args);
        assert!(ok && !out.contains("no longer exists"), "{out}");
    }
    let saved = fs::read_to_string(p.dir.join("build/options.toml")).unwrap();
    assert_eq!(saved, "ui = \"two\"\n");

    // A damaged file must not turn into a build with other options.
    p.write("build/options.toml", "extra = maybe\n");
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(
        !ok && out.contains("options.toml is damaged") && out.contains("Remove the file"),
        "{out}"
    );
}

#[test]
fn an_option_is_explained_with_what_it_adds() {
    let p = project("options-explain");
    p.write(
        "easypp.conf",
        "[options]\nui = ['one', 'two']\n\
         extra = { define = 'OUR_EXTRA', about = 'Adds forty', paths = ['src/tests/extra.cpp'] }\n",
    )
    .write("src/tests/extra.cpp", "#include <extra.h>\nint main() {}\n");
    let explain = |args: &[&str]| {
        let (ok, out) = easypp_in(&p, &[&["options"], args].concat());
        assert!(ok, "{out}");
        out
    };
    assert_eq!(
        explain(&["extra"]),
        "extra: Adds forty\n\n  value: off (the default)\n  used in: src/bin/app.cpp\n\n  \
         extra = on\n    defines OUR_EXTRA=1\n    only here: src/tests/extra.cpp\n    \
         packages: extra\n    tests: extra\n"
    );
    let ui = explain(&["ui", "--with", "ui=two"]);
    assert!(
        ui.contains("value: two (from the command line, the default is one)")
            && ui.contains("ui = one\n    defines WITH_UI_ONE=1\n    libraries: ui_one\n")
            && ui.contains("ui = two\n    defines WITH_UI_TWO=1\n    libraries: ui_two\n"),
        "{ui}"
    );
}

#[test]
fn names_that_do_not_match_are_reported() {
    let p = project("options-names");
    p.write(
        "easypp.conf",
        "[options]\nui = ['one', 'two']\nextra = { define = 'OUR_EXTRA' }\nsound = false\n\
         by_path = { paths = ['src/tests/one.cpp'] }\npasted = false\n\
         [[compile]]\npath = '**'\nflags = ['-DWITH_FLAG=1']\n",
    )
    .write("src/tests/one.cpp", "int main() {}\n")
    // The library of the side that is off, in a test that no option lists.
    .write(
        "src/tests/two.cpp",
        "#include \"ui_two/ui.h\"\nint main() { return ui() != 2; }\n",
    )
    .write(
        "src/libs/names/names.h",
        "// WITH_COMMENT\n#ifdef WITH_FLAG\n#endif\n#define WITH_LOCAL 1\n#if WITH_LOCAL\n#endif\n\
         #define WITH(name) (WITH_##name + 0)\n#if WITH(PASTED)\n#endif\n\
         #if defined(__linux__) \\\n    && defined(WITH_SOUNDS)\n#endif\n",
    )
    .write(
        "src/thirdparty/other/other.h",
        "#ifdef WITH_VENDOR\n#endif\n",
    );
    let (ok, out) = easypp_in(&p, &["options"]);
    assert!(ok, "{out}");
    let warnings: Vec<_> = out.lines().filter(|l| l.starts_with("warning")).collect();
    assert_eq!(warnings.len(), 3, "{out}");
    for (warning, expected) in warnings.iter().zip([
        "option \"sound\" changes nothing, because no file uses WITH_SOUND",
        "tests WITH_SOUNDS, which no option defines. Add `sounds = false` to [options]",
        "src/libs/ui_two is still built, but only src/tests/two.cpp uses it",
    ]) {
        assert!(warning.contains(expected), "{out}");
    }
    let expected = "option \"sound\" changes nothing";
    for (args, warned) in [
        (&["build", "--with", "sound"][..], true),
        (&["build", "--with", "pasted,by_path"], false),
        (&["build"], false),
        (&["options", "sound", "on"], true),
        (&["options", "extra", "on"], false),
    ] {
        let (ok, out) = easypp_in(&p, args);
        assert!(ok, "{args:?}: {out}");
        assert_eq!(out.contains(expected), warned, "{args:?}: {out}");
    }

    // A project without options learns what it could offer.
    p.write("easypp.conf", "");
    let (ok, out) = easypp_in(&p, &["options"]);
    assert!(
        ok && out.contains("declares no options") && out.contains("tests WITH_UI_TWO"),
        "{out}"
    );
}

#[test]
fn switching_an_option_rebuilds_only_the_files_that_see_it() {
    let p = Project::temporary("options-rebuild");
    let value = |name: &str, code: &str| {
        p.write(
            &format!("src/libs/parts/{name}.cpp"),
            &format!("#include \"parts.h\"\n{code}\nint {name}() {{ return VALUE; }}\n"),
        );
    };
    let test = |condition: &str| {
        format!("#if {condition}\n#define VALUE 1\n#else\n#define VALUE 0\n#endif")
    };
    p.write(
        "easypp.conf",
        "[options]\nssl = false\nzip = false\n\
         [[compile]]\npath = 'src/libs/parts/flag.cpp'\nflags = ['-DSECURE=WITH_SSL']\n",
    )
    .write(
        "src/libs/parts/parts.h",
        "#pragma once\n#include <string>\n#include <vector>\n\
         int direct(); int header(); int pasted(); int flag(); int other();\n",
    )
    .write(
        "src/libs/parts/config.h",
        "#if defined WITH_SSL\n#define VALUE 1\n#else\n#define VALUE 0\n#endif\n",
    )
    .write(
        "src/libs/parts/has.h",
        "#define HAS(name) (WITH_##name + 0)\n",
    )
    .write(
        "src/bin/app.cpp",
        "#include \"parts/parts.h\"\n#include <cstdio>\n\
         int main() { std::printf(\"value %d%d%d%d%d\\n\", direct(), header(), pasted(), flag(), other()); }\n",
    );
    value("direct", &test("WITH_SSL"));
    value("header", "#include \"config.h\"");
    value(
        "pasted",
        &format!("#include \"has.h\"\n{}", test("HAS(SSL)")),
    );
    value("flag", &test("SECURE"));
    value("other", &format!("// Without SSL\n{}", test("WITH_ZIP")));

    let run = |args: &[&str], value: &str, compiled: &[&str]| {
        let (ok, out) = easypp_in(&p, &[&["run"], args].concat());
        assert!(ok, "{args:?}: {out}");
        assert!(out.contains(&format!("value {value}\n")), "{args:?}: {out}");
        let mut files: Vec<_> = (out.lines())
            .filter_map(|line| line.trim().strip_prefix("Compiling src/"))
            .collect();
        files.sort_unstable();
        assert_eq!(files, compiled, "{args:?}: {out}");
    };
    let all = [
        "bin/app.cpp",
        "libs/parts/direct.cpp",
        "libs/parts/flag.cpp",
        "libs/parts/header.cpp",
        "libs/parts/other.cpp",
        "libs/parts/pasted.cpp",
    ];
    let ssl = [
        "libs/parts/direct.cpp",
        "libs/parts/flag.cpp",
        "libs/parts/header.cpp",
        "libs/parts/pasted.cpp",
    ];
    run(&[], "00000", &all);
    run(&["--with", "ssl"], "11110", &ssl);
    run(&["--with", "ssl"], "11110", &[]);
    run(&["--with", "ssl,zip"], "11111", &["libs/parts/other.cpp"]);
    run(&["--with", "zip"], "00001", &ssl);

    // A file that starts to use the option gets its current value.
    run(&["--with", "ssl"], "11110", &all[1..]);
    value("other", &test("WITH_SSL"));
    run(&["--with", "ssl"], "11111", &["libs/parts/other.cpp"]);
    run(&[], "00000", &all[1..]);
    // Any other change of the command still counts.
    let (ok, out) = easypp_in(&p, &["build", "--with", "zip", "--no-sanitize"]);
    assert!(ok && out.matches("Compiling").count() == all.len(), "{out}");
}

#[test]
fn an_option_in_a_module_reaches_its_importers() {
    if !have("clang++") || !have("clang-scan-deps") {
        return;
    }
    let p = Project::temporary("options-module-rebuild");
    p.write("easypp.conf", "[options]\nssl = false\n")
        .write(
            "src/libs/port/port.cppm",
            "export module port;\n#ifdef WITH_SSL\nexport constexpr int port = 44;\n#else\nexport constexpr int port = 80;\n#endif\n",
        )
        .write(
            "src/bin/app.cpp",
            "import port;\nint main() { return port; }\n",
        )
        .write("src/libs/names/names.cppm", "export module names;\nexport constexpr int names = 0;\n")
        .write("src/bin/other.cpp", "import names;\nint main() { return names; }\n");
    let (ok, out) = easypp_clang(&p, &["build"]);
    assert!(ok, "{out}");
    let (ok, out) = easypp_clang(&p, &["build", "--with", "ssl"]);
    assert!(ok, "{out}");
    for (file, compiled) in [
        ("src/libs/port/port.cppm", true),
        ("src/bin/app.cpp", true),
        ("src/libs/names/names.cppm", false),
        ("src/bin/other.cpp", false),
    ] {
        let line = format!("Compiling {file}\n");
        assert_eq!(out.contains(&line), compiled, "{file}: {out}");
    }
    for (args, status) in [
        (&["run", "app"][..], 80),
        (&["run", "app", "--with", "ssl"], 44),
        (&["run", "app"], 80),
    ] {
        let out = Command::new(easypp())
            .args(args)
            .current_dir(&p.dir)
            .env("CC", "clang")
            .env("CXX", "clang++")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(status), "{args:?}: {}", text(&out));
    }
}

#[test]
fn moc_runs_again_only_for_headers_that_see_an_option() {
    if !package("Qt6Core") {
        return;
    }
    let p = Project::temporary("options-moc");
    let counter = |name: &str, signal: &str| {
        format!(
            "#pragma once\n#include <QObject>\nclass {name} : public QObject {{\n    Q_OBJECT\nQ_SIGNALS:\n{signal}\n}};\n"
        )
    };
    p.write("easypp.conf", "[options]\nssl = false\n")
        .write(
            "src/bin/app/one.h",
            &counter("One", "#ifdef WITH_SSL\n    void secure();\n#endif"),
        )
        .write("src/bin/app/two.h", &counter("Two", "    void plain();"))
        .write(
            "src/bin/app/main.cpp",
            "#include \"one.h\"\n#include \"two.h\"\n#include <cstdio>\n\
             int main() { std::printf(\"value %d\\n\", One::staticMetaObject.methodCount() - Two::staticMetaObject.methodCount()); }\n",
        );
    let run = |args: &[&str]| {
        let out = p.run(args);
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    let first = run(&["run"]);
    assert!(first.contains("value -1\n"), "{first}");
    let second = run(&["run", "--with", "ssl"]);
    assert!(
        second.contains("value 0\n")
            && second.contains("Generating moc src/bin/app/one.h")
            && !second.contains("Generating moc src/bin/app/two.h"),
        "{second}"
    );
}

#[test]
#[cfg(unix)]
fn watch_follows_a_saved_value() {
    let p = project("options-watch");
    let mut watch = Watch::start(&p, Command::new(easypp()));
    let database = |text: &str| {
        fs::read_to_string(p.dir.join("compile_commands.json")).is_ok_and(|db| db.contains(text))
    };
    watch.until(|_| database("-DWITH_UI_ONE=1"));
    let (ok, out) = easypp_in(&p, &["options", "ui", "two"]);
    assert!(ok, "{out}");
    watch.until(|_| database("-DWITH_UI_TWO=1"));
}

#[test]
#[cfg(target_os = "linux")]
fn a_submitted_job_keeps_the_selection() {
    let p = project("options-submit");
    let (ok, out) = easypp_in(&p, &["options", "ui", "two"]);
    assert!(ok, "{out}");
    for (args, value) in [(&[][..], 2), (&["--with", "ui=one"], 1)] {
        let out = Command::new(easypp())
            .current_dir(&p.dir)
            .env_remove("SLURM_JOB_ID")
            .env_remove("SLURM_CLUSTER_NAME")
            .env_remove("SLURM_CONF")
            .args(["jobs", "submit", "--backend", "local"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        let id = String::from_utf8(out.stdout).unwrap().trim().to_owned();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let log = text(&p.run(&["jobs", "logs", &id]));
            if log.contains(&format!("value {value}\n")) {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "{args:?}: {log}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

/// Three libraries whose headers change with the options, and one macro that
/// only a source file uses.
fn sdk(name: &str) -> Project {
    let p = Project::temporary(name);
    p.write(
        "easypp.conf",
        "version = '1.2'\n[options]\nssl = false\nlog = false\nzip = false\nport = { define = 'NET_PORT=2' }\n",
    )
    .write(
        "src/libs/base/base.h",
        "#pragma once\n#define HAS(name) (WITH_##name + 0)\nstruct Base {\n#ifdef WITH_SSL\n    long secure;\n#endif\n    int value;\n};\n",
    )
    .write(
        "src/libs/net/net.h",
        "#pragma once\n#include \"base/base.h\"\nstruct Net {\n    Base base;\n#if HAS(ZIP)\n    long packed[4];\n#endif\n#if NET_PORT == 2\n    long port[8];\n#endif\n};\nint net_size();\n",
    )
    .write(
        "src/libs/net/net.cpp",
        "#include \"net.h\"\n#ifdef WITH_LOG\n#define EXTRA 0\n#else\n#define EXTRA 0\n#endif\nint net_size() { return int(sizeof(Net)) + EXTRA; }\n",
    )
    .write(
        "src/bin/check.cpp",
        "#include \"net/net.h\"\nint main() { return net_size() != int(sizeof(Net)); }\n",
    );
    p
}

#[test]
#[cfg(unix)]
fn users_of_an_installed_library_get_the_options_that_its_headers_need() {
    if !have("cmake") || !have("ninja") || !have("pkg-config") {
        return;
    }
    let p = sdk("options-installed");
    let client = p.dir.join("client");
    p.write("client/main.cpp", "#include <net/net.h>\nint main() { return net_size() != int(sizeof(Net)); }\n")
        .write(
            "client/CMakeLists.txt",
            "cmake_minimum_required(VERSION 3.25)\nproject(client CXX)\nset(CMAKE_CXX_STANDARD 23)\n\
             find_package(p REQUIRED CONFIG)\nadd_executable(client main.cpp)\ntarget_link_libraries(client p::net)\n",
        );
    let run = |command: &mut Command| {
        let out = command.output().unwrap();
        assert!(out.status.success(), "{command:?}: {}", text(&out));
        text(&out)
    };
    let selection = ["--with", "ssl,log,zip,port"];
    let native = p.dir.join("native");
    p.ok(&[
        &["install", "--release", "--prefix", native.to_str().unwrap()][..],
        &selection,
    ]
    .concat());
    p.ok(&[&["export-cmake"][..], &selection].concat());
    let exported = p.dir.join("exported");
    let build = p.dir.join("out");
    run(Command::new("cmake")
        .args(["-G", "Ninja", "-DCMAKE_BUILD_TYPE=Release", "-S"])
        .arg(&p.dir)
        .arg("-B")
        .arg(&build)
        .arg(format!("-DCMAKE_INSTALL_PREFIX={}", exported.display())));
    run(Command::new("cmake").arg("--build").arg(&build));
    run(Command::new("cmake").arg("--install").arg(&build));
    let listed = fs::read_to_string(p.dir.join("CMakeLists.txt")).unwrap();
    assert!(
        listed.contains("# With the project options log, port, ssl, zip."),
        "{listed}"
    );

    for prefix in [&native, &exported] {
        let config = outputs_with_extension(prefix, "pc");
        assert_eq!(config.len(), 2, "{config:?}");
        let metadata = config[0].parent().unwrap();
        let flags = |package: &str, kind: &str| {
            let out = run(Command::new("pkg-config")
                .args([kind, "--static", package])
                .env("PKG_CONFIG_PATH", metadata));
            out.split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let mut compile = flags("net", "--cflags");
        let mut defined: Vec<_> = (compile.iter())
            .filter(|flag| flag.starts_with("-D"))
            .map(String::as_str)
            .collect();
        defined.sort_unstable();
        assert_eq!(defined, ["-DNET_PORT=2", "-DWITH_SSL=1", "-DWITH_ZIP=1"]);
        let base = flags("base", "--cflags");
        let base: Vec<_> = base.iter().filter(|flag| flag.starts_with("-D")).collect();
        assert_eq!(base, ["-DWITH_SSL=1"]);

        compile.extend(flags("net", "--libs"));
        let program = client.join("direct");
        run(Command::new("c++")
            .arg(client.join("main.cpp"))
            .arg("-o")
            .arg(&program)
            .args(&compile));
        run(&mut Command::new(&program));

        let out = client.join("out");
        let _ = fs::remove_dir_all(&out);
        run(Command::new("cmake")
            .args(["-G", "Ninja", "-S"])
            .arg(&client)
            .arg("-B")
            .arg(&out)
            .arg(format!("-DCMAKE_PREFIX_PATH={}", prefix.display())));
        run(Command::new("cmake").arg("--build").arg(&out));
        run(&mut Command::new(out.join("client")));
    }

    // With the defaults there is nothing to define.
    let plain = p.dir.join("plain");
    p.ok(&["install", "--release", "--prefix", plain.to_str().unwrap()]);
    for file in outputs_with_extension(&plain, "pc") {
        assert!(
            !fs::read_to_string(&file).unwrap().contains("-D"),
            "{file:?}"
        );
    }
}

#[test]
fn a_package_cannot_change_what_an_option_means() {
    let p = project("options-package-clash");
    p.write(
        "sdk/extra.pc",
        "Name: extra\nDescription: fixture\nVersion: 1\nCflags: -I${pcfiledir} -DWITH_UI_TWO=1\n",
    );
    let (ok, out) = easypp_in(&p, &["build", "--with", "extra"]);
    assert!(
        !ok && out.contains(
            "extra defines WITH_UI_TWO=1, but an option in easypp.conf has the same macro and leaves it undefined"
        ),
        "{out}"
    );
    // The package does not matter to a build without it, or if both agree.
    for (args, value) in [(&["run"][..], 1), (&["run", "--with", "extra,ui=two"], 42)] {
        let (ok, out) = easypp_in(&p, args);
        assert!(ok && out.contains(&format!("value {value}\n")), "{out}");
    }
}

#[test]
#[cfg(target_os = "linux")]
fn packages_of_two_variants_do_not_replace_each_other() {
    let p = sdk("options-packages");
    p.write(
        "easypp.conf",
        "version = '1.2'\n[options]\nssl = false\nlog = true\nui = ['qt', 'gtk']\n",
    )
    .write(
        "src/libs/net/net.h",
        "#pragma once\n#include \"base/base.h\"\nstruct Net { Base base; };\nint net_size();\n",
    );
    let package = |args: &[&str]| {
        p.ok(&[&["package", "--release", "--output-dir", "dist"][..], args].concat());
    };
    let binary = ["--format", "deb", "--format", "zip"];
    let recipes = ["--format", "easybuild", "--format", "spack"];
    let variant = ["--with", "ssl,ui=gtk", "--without", "log"];
    package(&binary);
    package(&[&binary[..], &variant].concat());
    package(&recipes);
    package(&[&recipes[..], &variant].concat());
    let suffix = "-no-log-ssl-ui-gtk";
    let files: Vec<_> = ["deb", "zip", "eb"]
        .iter()
        .flat_map(|extension| outputs_with_extension(&p.dir.join("dist"), extension))
        .map(|file| file.file_name().unwrap().to_str().unwrap().to_owned())
        .collect();
    for extension in [".zip", ".eb", ".deb"] {
        let (variants, plain): (Vec<_>, Vec<_>) = (files.iter())
            .filter(|file| file.ends_with(extension))
            .partition(|file| file.ends_with(&format!("{suffix}{extension}")));
        assert_eq!((variants.len(), plain.len()), (1, 1), "{files:?}");
    }
    let recipe = p.dir.join(format!("dist/easybuild/p-1.2{suffix}.eb"));
    let recipe = fs::read_to_string(recipe).unwrap();
    assert!(
        recipe.contains(&format!("versionsuffix = \"{suffix}\"\n"))
            && recipe.contains(&format!("sources = [\"p-1.2{suffix}.tar.gz\"]"))
            && recipe.contains("with the options log off, ssl, ui=gtk"),
        "{recipe}"
    );
    assert!(p.exists(&format!("dist/easybuild/p-1.2{suffix}.tar.gz")));
    let plain = fs::read_to_string(p.dir.join("dist/easybuild/p-1.2.eb")).unwrap();
    assert!(
        plain.contains("sources = [SOURCE_TAR_GZ]") && !plain.contains("versionsuffix"),
        "{plain}"
    );
    let spack = outputs_with_extension(&p.dir.join("dist/spack"), "py");
    let spack = fs::read_to_string(&spack[0]).unwrap();
    assert!(
        spack.contains("\"\"\"p 1.2 with the options log off, ssl, ui=gtk\"\"\""),
        "{spack}"
    );
}

#[test]
fn a_frozen_build_names_the_option_that_differs() {
    let p = project("options-frozen");
    let (ok, out) = easypp_in(&p, &["build", "--report", "--with", "ui=two"]);
    assert!(ok, "{out}");
    let report = p.dir.join("report.json");
    fs::rename(p.dir.join("build/debug/build-report.json"), &report).unwrap();
    let recorded = &read_json(&report)["options"];
    assert_eq!(recorded, &serde_json::json!({"extra": false, "ui": "two"}));
    let frozen = |args: &[&str]| {
        easypp_in(
            &p,
            &[&["build", "--frozen", "report.json"][..], args].concat(),
        )
    };
    let (ok, out) = frozen(&["--with", "ui=two"]);
    assert!(ok, "{out}");
    let (ok, out) = frozen(&["--with", "extra"]);
    let expected = "frozen build: option \"extra\" is on, not off, option \"ui\" is one, not two. Repeat the build of the report with --without extra --with ui=two";
    assert!(!ok && out.contains(expected), "{out}");
    assert!(!out.contains("Compiling"), "{out}");
}

/// The compiler flags that the exported CMake files give users of a library.
fn exported_definitions(p: &Project, library: &str) -> Vec<String> {
    let file = p.dir.join(format!("cmake/{library}.pc.in"));
    let config = fs::read_to_string(file).unwrap();
    (config.split_whitespace())
        .filter_map(|flag| flag.strip_prefix("-D"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn exported_modules_and_generated_headers_need_their_options_too() {
    let selection = ["export-cmake", "--with", "wide,log"];
    if have("clang++") && have("clang-scan-deps") {
        let p = Project::temporary("options-export-module");
        p.write("easypp.conf", "[options]\nwide = false\nlog = false\n")
            .write(
                "src/libs/net/net.cppm",
                "export module net;\nexport struct Net {\n#ifdef WITH_WIDE\n    long wide;\n#endif\n    int value;\n};\n",
            )
            .write(
                "src/libs/net/log.cpp",
                "#ifdef WITH_LOG\nint log() { return 1; }\n#endif\n",
            );
        let (ok, out) = easypp_clang(&p, &selection);
        assert!(ok, "{out}");
        assert_eq!(exported_definitions(&p, "net"), ["WITH_WIDE=1"]);
    }
    if have("python3") {
        let p = Project::temporary("options-export-generated");
        p.write("easypp.conf", "[options]\nwide = false\nlog = false\n")
            .write(
                "src/libs/net/net.cpp",
                "#include \"made.h\"\nint net() { return int(sizeof(Net)); }\n",
            )
            .write(
                "src/libs/net/net.txt",
                "struct Net {\n#ifdef WITH_WIDE\n    long wide;\n#endif\n    int value;\n};\n",
            )
            .write(
                "easypp/generate.py",
                r#"from easypp import generate

@generate("src/libs/net/net.txt", "made.h")
def header(source, output):
    output.write_text(source.read_text())
"#,
            );
        // Only a template of the generator names the macro.
        let (ok, out) = easypp_in(&p, &selection);
        assert!(ok && !out.contains("changes nothing"), "{out}");
        assert_eq!(exported_definitions(&p, "net"), ["WITH_WIDE=1"]);
    }
}

/// A program that uses the libraries net and parser, which also uses net.
/// The files of the option tls are only there while it is on.
fn with_dependencies(name: &str) -> Project {
    let p = Project::temporary(name);
    p.write(
        "net/easypp.conf",
        "[options]\ntls = { define = 'NET_TLS', paths = ['src/tls'] }\nlog = false\n\
         ui = ['qt', 'gtk']\n",
    )
    .write(
        "net/include/net/net.h",
        "#pragma once\nstruct Net {\n#ifdef NET_TLS\n    long tls[4];\n#endif\n    int value;\n};\nint net_size();\nint net_tls();\n",
    )
    .write(
        "net/src/net.cpp",
        "#include \"net/net.h\"\n#ifdef NET_TLS\n#include \"tls/tls.h\"\n#endif\n\
         int net_size() { return int(sizeof(Net)); }\nint net_tls() {\n#ifdef NET_TLS\n    return tls();\n#else\n    return 0;\n#endif\n}\n",
    )
    .write("net/src/tls/tls.h", "int tls();\n")
    .write(
        "net/src/tls/tls.cpp",
        "#include \"tls.h\"\nint tls() { return 7; }\n",
    )
    .write("parser/include/parser/parser.h", "int parse();\n")
    .write(
        "parser/src/parser.cpp",
        "#include \"parser/parser.h\"\n#include <net/net.h>\nint parse() { return net_size() == int(sizeof(Net)); }\n",
    )
    .write(
        "app/src/libs/use/use.h",
        "#include <net/net.h>\n#ifdef WITH_LOG\n#endif\ninline int use() { return net_tls(); }\n",
    )
    .write(
        "app/src/bin/app.cpp",
        "#include <cstdio>\n#include <net/net.h>\n#include <parser/parser.h>\n#include \"use/use.h\"\n\
         int main() { std::printf(\"net %d %d %d\\n\", net_size() == int(sizeof(Net)), use(), parse()); }\n",
    );
    dependency_options(&p, "", "");
    p
}

/// What the program and parser ask of net.
fn dependency_options(p: &Project, app: &str, parser: &str) {
    p.write(
        "app/easypp.conf",
        &format!(
            "[options]\nssl = false\n[dependencies]\nnet = {{ path = '../net'{app} }}\nparser = {{ path = '../parser' }}\n"
        ),
    )
    .write(
        "parser/easypp.conf",
        &format!("[dependencies]\nnet = {{ path = '../net'{parser} }}\n"),
    );
}

fn easypp_app(p: &Project, args: &[&str]) -> (bool, String) {
    let out = Command::new(easypp())
        .args(args)
        .current_dir(p.dir.join("app"))
        .output()
        .unwrap();
    (out.status.success(), text(&out))
}

#[test]
fn anyone_can_ask_for_an_option_of_a_dependency() {
    let p = with_dependencies("options-dependency");
    let (ok, out) = easypp_app(&p, &["options"]);
    assert!(
        ok && out.contains("Run `easypp deps install` to see the options of net, parser."),
        "{out}"
    );
    let mut first = true;
    for (app, parser, tls, from) in [
        ("", "", "0", None),
        ("", ", with = ['tls']", "7", Some("parser")),
        (
            ", with = ['tls', 'ui=gtk']",
            ", with = ['tls']",
            "7",
            Some("parser, this project"),
        ),
        (", with = ['tls']", "", "7", Some("this project")),
        ("", "", "0", None),
    ] {
        dependency_options(&p, app, parser);
        let (ok, out) = easypp_app(&p, &["run"]);
        assert!(ok && out.contains(&format!("net 1 {tls} 1\n")), "{out}");
        let compiled = out.contains("net/src/tls/tls.cpp");
        assert!(tls == "7" || !compiled, "{out}");
        // What is asked of a dependency does not change its files.
        assert_eq!(out.contains("Copying net"), first, "{out}");
        first = false;
        let (ok, out) = easypp_app(&p, &["options"]);
        let line = match from {
            Some(from) => format!("  tls  on  (asked for by {from})\n"),
            None => "  tls  off\n".into(),
        };
        assert!(ok && out.contains(&line), "{out}");
        assert!(out.contains("Options of net:\n  log  off\n"), "{out}");
        assert!(!out.contains("no option defines"), "{out}");
    }

    // Two libraries can ask for different options of one that they share.
    p.write(
        "app/easypp.conf",
        "[dependencies]\nparser = { path = '../parser' }\n",
    );
    for (library, parser, tls) in [("'log'", "'tls'", 7), ("'ui=gtk'", "'log'", 0)] {
        p.write(
            "app/src/libs/use/easypp.conf",
            &format!("[dependencies]\nnet = {{ path = '../../../../net', with = [{library}] }}\n"),
        )
        .write(
            "parser/easypp.conf",
            &format!("[dependencies]\nnet = {{ path = '../net', with = [{parser}] }}\n"),
        );
        let (ok, out) = easypp_app(&p, &["run"]);
        assert!(ok && out.contains(&format!("net 1 {tls} 1\n")), "{out}");
        assert!(!out.contains("Copying net"), "{out}");
        let (ok, out) = easypp_app(&p, &["options"]);
        assert!(
            ok && out.contains("  log  on  (asked for by src/libs") == (tls == 7),
            "{out}"
        );
    }
    p.remove("app/src/libs/use/easypp.conf");

    dependency_options(&p, ", with = ['ui=qt']", ", with = ['ui=gtk']");
    for (app, expected) in [
        (
            "'ui=qt'",
            "of net: this project asks for ui=qt, and a build can only have one of them",
        ),
        (
            "'tsl'",
            "this project asks for \"tsl\" of net: net only has: log, tls, ui",
        ),
        ("'ui'", "write \"ui=qt\" or \"ui=gtk\""),
        ("'tls=on'", "it is a switch, so write \"tls\""),
    ] {
        dependency_options(&p, &format!(", with = [{app}]"), ", with = ['ui=gtk']");
        let (ok, out) = easypp_app(&p, &["build"]);
        assert!(!ok && out.contains(expected), "{app}: {out}");
    }
    p.write(
        "app/easypp.conf",
        "[dependencies]\nparser = { path = '../parser', with = ['x'] }\n",
    );
    let (ok, out) = easypp_app(&p, &["build"]);
    let expected = "asks for \"x\" of parser: parser declares no options in easypp.conf";
    assert!(!ok && out.contains(expected), "{out}");
}

#[test]
fn everything_that_reads_a_project_knows_the_options_of_dependencies() {
    let p = with_dependencies("options-dependency-everywhere");
    dependency_options(&p, "", ", with = ['tls']");
    let (ok, out) = easypp_app(&p, &["build", "--report"]);
    assert!(ok, "{out}");
    let report = p.dir.join("app/build/debug/build-report.json");
    let recorded = read_json(&report);
    assert_eq!(recorded["dependency_options"]["net"]["tls"], true);
    fs::rename(&report, p.dir.join("app/report.json")).unwrap();
    let frozen = ["build", "--frozen", "report.json"];
    let (ok, out) = easypp_app(&p, &frozen);
    assert!(ok, "{out}");

    // Users of the installed library need the macro too.
    let prefix = p.dir.join("prefix");
    let (ok, out) = easypp_app(
        &p,
        &["install", "--release", "--prefix", prefix.to_str().unwrap()],
    );
    assert!(ok, "{out}");
    let (ok, out) = easypp_app(&p, &["export-cmake"]);
    assert!(ok, "{out}");
    let installed = (outputs_with_extension(&prefix, "pc").into_iter())
        .find(|file| file.ends_with("net.pc"))
        .unwrap();
    for file in [installed, p.dir.join("app/cmake/net.pc.in")] {
        let config = fs::read_to_string(&file).unwrap();
        assert!(config.contains("-DNET_TLS=1"), "{config}");
        assert!(!config.contains("WITH_"), "{config}");
    }

    // The copies of the sources are the same, but the build is not.
    dependency_options(&p, "", "");
    let (ok, out) = easypp_app(&p, &["deps", "install"]);
    assert!(ok, "{out}");
    let (ok, out) = easypp_app(&p, &frozen);
    assert!(!ok && out.contains("frozen build: "), "{out}");
    assert!(!out.contains("Compiling"), "{out}");

    // Code that is still built cannot use the files of an option that is off.
    p.write(
        "net/src/net.cpp",
        "#include \"net/net.h\"\n#include \"tls/tls.h\"\nint net_size() { return 0; }\nint net_tls() { return tls(); }\n",
    );
    let (ok, out) = easypp_app(&p, &["build"]);
    let expected =
        "Turn it on with with = [\"tls\"] for net in the [dependencies] of easypp.conf, or";
    assert!(!ok && out.contains(expected), "{out}");
}

#[test]
fn a_macro_has_one_meaning_in_the_whole_build() {
    let p = with_dependencies("options-shared-macro");
    p.write("net/easypp.conf", "[options]\nssl = false\n");
    let (ok, out) = easypp_app(&p, &["build"]);
    assert!(ok, "{out}");
    let (ok, out) = easypp_app(&p, &["build", "--with", "ssl"]);
    let expected = "option ssl of net and option ssl both have the macro WITH_SSL, but ssl defines it as 1 and ssl of net leaves it undefined";
    assert!(!ok && out.contains(expected), "{out}");
    dependency_options(&p, ", with = ['ssl']", "");
    let (ok, out) = easypp_app(&p, &["build", "--with", "ssl"]);
    assert!(ok, "{out}");

    // A copy in src/thirdparty has its own defaults. A library of the project
    // uses the options of the project.
    p.write("app/easypp.conf", "")
        .write(
            "app/src/thirdparty/pack/easypp.conf",
            "[options]\nfast = true\n",
        )
        .write(
            "app/src/thirdparty/pack/src/pack.c",
            "#include \"pack.h\"\nint pack(void) { return WITH_FAST; }\n",
        )
        .write(
            "app/src/thirdparty/pack/include/pack.h",
            "int pack(void);\n",
        )
        .write(
            "app/src/bin/app.cpp",
            "extern \"C\" {\n#include <pack.h>\n}\nint main() { return pack() != 1; }\n",
        )
        .remove("app/src/libs/use/use.h");
    let (ok, out) = easypp_app(&p, &["run"]);
    assert!(ok, "{out}");
    p.write("app/src/libs/use/use.h", "")
        .write("app/src/libs/use/easypp.conf", "[options]\nx = false\n");
    let (ok, out) = easypp_app(&p, &["build"]);
    assert!(!ok && out.contains("cannot declare options"), "{out}");
}

#[test]
fn a_choice_selects_the_package_of_a_header() {
    let p = Project::temporary("options-headers");
    p.write(
        "easypp.conf",
        "[options.blas]\ndefault = 'one'\nchoices.one = { headers = { 'blas.h' = 'first' } }\n\
         choices.two = { headers = { 'blas.h' = 'second' } }\n\
         choices.three = { headers = { 'blas.h' = 'third' } }\nchoices.any = {}\n",
    )
    .write(
        "src/bin/app.cpp",
        "#include <cstdio>\n#include <blas.h>\nint main() { std::printf(\"blas %d\\n\", BLAS); }\n",
    );
    for (package, value) in [("blas", 9), ("first", 1), ("second", 2)] {
        p.write(
            &format!("sdk/{package}/blas.h"),
            &format!("#define BLAS {value}\n"),
        )
        .write(
            &format!("sdk/{package}.pc"),
            &format!("Name: {package}\nDescription: fixture\nVersion: 1\nCflags: -I${{pcfiledir}}/{package}\n"),
        );
    }
    // Going back and forth also checks that no stored answer is wrong.
    for (choice, value) in [("one", 1), ("any", 9), ("two", 2), ("one", 1), ("any", 9)] {
        let option = format!("blas={choice}");
        let (ok, out) = easypp_in(&p, &["run", "--with", &option]);
        assert!(ok && out.contains(&format!("blas {value}\n")), "{out}");
    }
    let (ok, out) = easypp_in(&p, &["build", "--with", "blas=three"]);
    let expected =
        "pkg-config package \"third\" pinned for <blas.h> by option blas=three is unavailable";
    assert!(!ok && out.contains(expected), "{out}");
    // The name of the package on this machine wins.
    for (command, expected) in [
        (&["run"][..], "blas 2\n"),
        (
            &["info", "--explain"],
            "provider pinned by EASYPP_HEADER_PROVIDERS",
        ),
    ] {
        let out = Command::new(easypp())
            .args(command)
            .args(["--with", "blas=three"])
            .current_dir(&p.dir)
            .env("PKG_CONFIG_LIBDIR", p.dir.join("sdk"))
            .env_remove("PKG_CONFIG_PATH")
            .env("EASYPP_HEADER_PROVIDERS", r#"{"blas.h":"second"}"#)
            .output()
            .unwrap();
        assert!(text(&out).contains(expected), "{}", text(&out));
    }

    let (ok, out) = easypp_in(&p, &["options", "blas"]);
    assert!(
        ok && out.contains(
            "blas = two\n    defines WITH_BLAS_TWO=1\n    takes <blas.h> from second\n    packages: second\n"
        ),
        "{out}"
    );
    let (ok, out) = easypp_in(&p, &["info", "--explain", "--with", "blas=two"]);
    assert!(
        ok && out.contains("provider selected by an option in easypp.conf\n  Provider second\n"),
        "{out}"
    );
    let (ok, out) = easypp_in(&p, &["export-cmake", "--with", "blas=two"]);
    let cmake = fs::read_to_string(p.dir.join("CMakeLists.txt")).unwrap();
    assert!(
        ok && cmake.contains("second") && !cmake.contains("first"),
        "{cmake}\n{out}"
    );

    let (ok, out) = easypp_in(&p, &["options"]);
    assert!(ok && !out.contains("warning"), "{out}");
    let conf = fs::read_to_string(p.dir.join("easypp.conf")).unwrap();
    p.write("easypp.conf", &conf.replace("'blas.h'", "'blas/blas.h'"));
    let (ok, out) = easypp_in(&p, &["options"]);
    assert!(
        ok && out.contains("no file includes <blas/blas.h>"),
        "{out}"
    );
}

/// A library cannot use what is off, but only the switched-off program needs it.
#[test]
fn a_library_that_is_left_out_can_use_a_switched_off_folder() {
    let p = gui_project(
        "options-unneeded",
        "[options]\ngui = { paths = ['src/bin/viewer', 'src/libs/charts'] }\n",
    );
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(
        ok && out.contains("Skipped src/bin/viewer, src/libs/charts, src/libs/widgets (options)"),
        "{out}"
    );
    // A program that is still built needs the library.
    p.write(
        "src/bin/other.cpp",
        "#include \"widgets/widgets.h\"\nint main() { return widgets(); }\n",
    );
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(
        !ok && out.contains("src/libs/widgets/widgets.cpp includes charts/charts.h, but src/libs/charts belongs to option \"gui\", which is off"),
        "{out}"
    );
}

#[test]
fn a_vendored_library_is_found_by_its_folder_name() {
    let p = Project::temporary("options-vendor");
    p.write("easypp.conf", "[options]\nzip = false\n")
        .write("src/thirdparty/zip/zip.h", "int zip(void);\n")
        .write(
            "src/thirdparty/zip/zip.c",
            "#include \"zip.h\"\nint zip(void) { return 3; }\n",
        )
        .write(
            "src/bin/app.c",
            "#ifdef WITH_ZIP\n#include <zip/zip.h>\n#endif\nint main(void) { return 0; }\n",
        );
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(
        ok && out.contains("Skipped src/thirdparty/zip (options)"),
        "{out}"
    );
    // The active code spells the header in another way than the rest.
    p.write(
        "src/bin/app.c",
        "#include <zip/zip.h>\n#ifdef WITH_ZIP\n#include <zip.h>\n#endif\nint main(void) { return zip() - 3; }\n",
    );
    let (ok, out) = easypp_in(&p, &["run"]);
    assert!(ok && !out.contains("Skipped"), "{out}");
}

#[test]
fn a_recipe_has_the_generator_inputs_of_a_library_that_is_left_out() {
    if !have("python3") || !have("cmake") {
        return;
    }
    let p = backends(
        "options-recipe",
        CHOICES,
        "#ifdef WITH_UI_TWO\n#include \"ui_two/ui.h\"\n#else\n#include \"ui_one/ui.h\"\n#endif\nint main() { return ui(); }\n",
    );
    p.write("src/libs/ui_two/icon.txt", "2").write(
        "easypp/generate.py",
        r#"from easypp import *

@generate("src/libs/ui_two/*.txt", "{stem}.inc")
def icon(source, output):
    output.write_text(source.read_text())
"#,
    );
    let (ok, out) = easypp_in(
        &p,
        &["package", "--format", "easybuild", "--output-dir", "out"],
    );
    assert!(ok && out.contains("Skipped src/libs/ui_two"), "{out}");
    let archives = outputs_with_extension(&p.dir.join("out"), "gz");
    let run = |command: &mut Command| {
        let out = command.current_dir(&p.dir).output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
    };
    fs::create_dir(p.dir.join("site")).unwrap();
    run(Command::new("tar").arg("xf").arg(&archives[0]).args([
        "-C",
        "site",
        "--strip-components",
        "1",
    ]));
    assert!(p.exists("site/src/libs/ui_two/icon.txt"));
    assert!(!p.exists("site/src/libs/ui_two/ui.cpp"));
    run(Command::new("cmake").args(["-S", "site", "-B", "site/out"]));
}

/// Two options that take one header must move to another package together.
#[test]
fn a_conflicting_value_is_saved_with_a_warning() {
    let p = Project::temporary("options-conflict");
    let choices =
        "{ headers = { 'blas.h' = 'one' } }\nchoices.two = { headers = { 'blas.h' = 'two' } }\n";
    p.write(
        "easypp.conf",
        &format!(
            "[options.blas]\ndefault = 'one'\nchoices.one = {choices}\
             [options.solver]\ndefault = 'one'\nchoices.one = {choices}"
        ),
    )
    .write("src/bin/app.c", "int main(void) { return 0; }\n");
    let conflict = "takes <blas.h> from two, but";
    // One value that is impossible now does not hide the others.
    let (ok, out) = easypp_in(&p, &["options", "blas"]);
    assert!(
        ok && out.contains("defines WITH_BLAS_ONE=1")
            && out.contains("cannot be built")
            && out.contains(conflict),
        "{out}"
    );
    let (ok, out) = easypp_in(&p, &["options", "blas", "two"]);
    assert!(
        ok && out.contains("Saved blas = two") && out.contains("warning: "),
        "{out}"
    );
    let (ok, out) = easypp_in(&p, &["build"]);
    assert!(!ok && out.contains("<blas.h>"), "{out}");
    let (ok, out) = easypp_in(&p, &["options", "solver", "two"]);
    assert!(ok && !out.contains("Change one of them"), "{out}");
    let (ok, out) = easypp_in(&p, &["options"]);
    assert!(ok, "{out}");
}

#[test]
fn checks_and_kernel_tests_know_the_options_of_dependencies() {
    let p = with_dependencies("options-dependency-checks");
    p.write(
        "net/src/tls/tls.cpp",
        "#include \"tls.h\"\n#include <zlib.h>\nint tls() { return 7; }\n",
    );
    let (ok, out) = easypp_app(&p, &["build"]);
    assert!(ok, "{out}");
    let (_, out) = easypp_app(&p, &["info", "--explain"]);
    assert!(out.contains("Ready") && !out.contains("zlib.h"), "{out}");
    dependency_options(&p, ", with = ['tls']", "");
    let (_, out) = easypp_app(&p, &["info", "--explain"]);
    assert!(out.contains("zlib.h"), "{out}");

    // This request fails wherever the options of dependencies are read.
    dependency_options(&p, ", with = ['gone']", "");
    p.write("app/src/kernel-module/module.c", "");
    let kernel = ["--target", "aarch64-linux-gnu", "--kernel-build", "."];
    for command in [
        &["test", "--program", "app"][..],
        &["cuda-arch"],
        &["info", "--check"],
    ] {
        let target = if command[0] == "test" {
            &kernel[..]
        } else {
            &[]
        };
        let (ok, out) = easypp_app(&p, &[command, target].concat());
        assert!(!ok && out.contains("net only has:"), "{command:?}: {out}");
    }
    // In a fresh checkout, the GPU can be chosen before the first build.
    fs::remove_dir_all(p.dir.join("app/src/thirdparty")).unwrap();
    let (_, out) = easypp_app(&p, &["cuda-arch"]);
    assert!(
        out.contains("this project has no .cu sources to configure"),
        "{out}"
    );
}

#[test]
fn unused_vendor_adapter_cannot_require_a_disabled_library() {
    let p = Project::temporary("options-headers");
    p.write(
        "easypp.conf",
        "[options]\ngpu = { paths = ['src/libs/gpu'] }\n",
    )
    .write("src/libs/gpu/gpu.h", "#define VALUE 42\n")
    .write("src/thirdparty/grid/include/grid.h", "#define SIDE 2\n")
    .write(
        "src/thirdparty/grid/include/adapter.h",
        "#include <gpu/gpu.h>\n",
    )
    .write(
        "src/bin/basic.c",
        "#include <grid.h>\nint main(void){return SIDE!=2;}\n",
    );
    p.ok(&["run", "--release"]);
    p.write(
        "src/bin/basic.c",
        "#include <adapter.h>\nint main(void){return VALUE!=42;}\n",
    );
    assert!(p.fails(&["build", "--release"]).contains("--with gpu"));
    p.ok(&["run", "--release", "--with", "gpu"]);
}
