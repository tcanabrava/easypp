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
