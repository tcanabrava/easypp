use super::support::*;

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
fn help_exposes_nested_commands_and_command_specific_options() {
    let p = Project::new("help");
    assert!(p.ok(&[]).contains("easypp help deps add"));
    for flags in [
        &["--release"][..],
        &["--env", "missing.env"],
        &["--target", "arm-none-eabi"],
    ] {
        let out = p.run(flags);
        assert_eq!(out.status.code(), Some(2), "{}", text(&out));
        assert!(text(&out).contains("subcommand"), "{}", text(&out));
    }
    for args in [["--release"], ["hpc"]] {
        assert!(!p.fails(&args).contains("hpc-probe"));
    }
    let dependencies = p.ok(&["deps", "--help"]);
    assert!(dependencies.contains("add") && dependencies.contains("install"));
    let add = p.ok(&["help", "deps", "add"]);
    for argument in [
        "<PACKAGE>",
        "--conan",
        "--vcpkg",
        "--spack",
        "--mxe",
        "--build-missing",
    ] {
        assert!(add.contains(argument), "missing {argument} in {add}");
    }
    let completions = p.ok(&["completions", "bash"]);
    assert!(completions.contains("_easypp") && completions.contains("run"));
    assert!(p.ok(&["test", "--help"]).contains("--timeout"));
    assert!(!p.ok(&["run", "--help"]).contains("--timeout"));
    assert!(p.fails(&["build", "-j0"]).contains("0"));
    let root = p.ok(&[]);
    assert!(!root.contains("--kernel-build"));
    let info = p.ok(&["info", "--help"]);
    assert!(
        info.contains("implies --check") && info.contains("--board"),
        "{info}"
    );
    assert!(
        info.contains("--jobs") && !info.contains("--no-provision"),
        "{info}"
    );
    assert!(
        p.fails(&["info", "--no-provision"])
            .contains("does not apply to easypp info")
    );
    for action in ["lint", "export-cmake", "watch"] {
        assert!(!p.ok(&[action, "--help"]).contains("--no-provision"));
    }
    let build = p.ok(&["build", "--help"]);
    assert!(build.contains("--kernel-build"));
    for section in ["Build options:", "Environment:", "Targets:"] {
        assert!(build.contains(section), "{build}");
    }
    assert!(!p.ok(&["help", "new"]).contains("--release"));
    assert!(!p.ok(&["jobs", "logs", "--help"]).contains("--jobs"));
    assert!(p.ok(&["jobs", "submit", "--help"]).contains("--jobs"));
    assert!(p.ok(&["deps", "add", "--help"]).contains("--target"));
    for args in [
        &["--release", "new", "unused"][..],
        &["new", "unused", "--release"],
        &["jobs", "logs", "--release"],
        &["--release", "jobs", "logs"],
    ] {
        assert!(p.fails(args).contains("--release does not apply"));
    }
    assert!(!p.exists("unused"));
    for removed in [
        "init", "doctor", "status", "logs", "submit", "archive", "restore", "cancel", "--watch",
        "--search", "--new",
    ] {
        p.fails(&[removed, "--help"]);
    }
    p.fails(&["build", "--test"]);
    p.fails(&["deps", "install", "--", "--build=missing"]);
}

#[test]
fn repeated_options_across_commands_fail_before_project_changes() {
    let p = Project::temporary("repeated-options");
    p.write("build/debug/keep", "important");
    for args in [
        &["--environment", "lab", "clean", "--environment=local"][..],
        &["--linkage=shared", "clean", "--linkage", "static"],
        &["--env", "first", "deps", "install", "--env", "second"],
        &["jobs", "-j1", "submit", "--jobs", "2"],
        &["-r", "build", "--release"],
    ] {
        let out = p.run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out));
        assert!(text(&out).contains("multiple times"), "{}", text(&out));
        assert!(p.exists("build/debug/keep"));
    }
    p.write(
        "src/bin/main.c",
        "#include <stdio.h>\nint main(int argc, char **argv) { if (argc > 1) puts(argv[1]); }\n",
    );
    assert!(
        p.ok(&["-r", "run", "--", "--release"])
            .contains("--release")
    );
}

#[test]
fn dependency_options_reject_incompatible_requests_before_project_setup() {
    let p = Project::temporary("deps-options");
    p.write("src/bin/main.c", "int main() {}\n")
        .write("easypp.conf", "invalid TOML");
    for action in ["add", "install"] {
        let help = p.ok(&["deps", action, "--help"]);
        for flag in ["--linkage", "--no-cache", "--no-sanitize", "--no-provision"] {
            assert!(!help.contains(flag), "{help}");
        }
        assert!(
            help.contains("--environment") && help.contains("--target"),
            "{help}"
        );
    }
    assert!(p.ok(&["install", "--help"]).contains("--linkage"));
    for args in [
        &["--no-provision", "deps", "install"][..],
        &["deps", "--no-provision", "add", "fmt/11"],
        &["deps", "install", "--no-provision"],
    ] {
        assert!(p.fails(args).contains("cannot be used with --no-provision"));
    }
    for provider in ["--spack", "--vcpkg", "--mxe"] {
        let out = p.fails(&["deps", "add", provider, "fmt", "--build-missing"]);
        assert!(
            out.contains(provider) && out.contains("--build-missing"),
            "{out}"
        );
    }
    assert!(!p.exists("build"));
}

#[test]
fn new_project_builds_runs_and_tests() {
    let p = Project::new("new");
    assert!(p.ok(&["run"]).contains("Hello, world!"));
    assert!(p.ok(&["test"]).contains("1 passed; 0 failed"));
    assert!(p.exists("compile_commands.json"));
    assert!(p.exists(".clang-format") && p.exists(".clang-tidy"));
    assert!(
        fs::read_to_string(p.dir.join(".gitignore"))
            .unwrap()
            .lines()
            .any(|line| line == "/.cache/")
    );
    assert!(p.ok(&["--version"]).starts_with("easypp "));
    let hint = p.ok(&["new", "my project"]);
    assert!(hint.contains("cd 'my project' && easypp run"), "{hint}");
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
fn scaffold_preserves_existing_symlinks() {
    use std::os::unix::fs::symlink;

    let p = Project::temporary("scaffold-links");
    fs::create_dir(&p.dir).unwrap();
    let missing = p.dir.join("missing");
    symlink(&missing, p.dir.join("linked-project")).unwrap();
    assert!(
        p.fails(&["new", "linked-project"])
            .contains("already exists")
    );
    assert!(!missing.exists());

    symlink(&missing, p.dir.join("src")).unwrap();
    assert!(p.fails(&["new", "."]).contains("src/ already exists"));
    p.remove("src");

    symlink(&missing, p.dir.join(".clang-format")).unwrap();
    p.ok(&["new", "."]);
    assert_eq!(fs::read_link(p.dir.join(".clang-format")).unwrap(), missing);
    assert!(!missing.exists());
    assert!(p.exists("src/bin/hello.cpp"));
}

#[test]
fn completions_follow_visible_options_without_loading_the_project() {
    let p = Project::new("completions");
    p.write(".env", "malformed assignment\n");
    for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
        let out = p.run(&["completions", shell]);
        assert!(out.status.success(), "{shell}: {}", text(&out));
        assert!(out.stderr.is_empty(), "{}", text(&out));
        assert!(text(&out).contains("easypp"), "{shell}");
    }
    let script = p.ok(&["completions", "bash"]);
    p.write("completion.bash", &script);
    let out = Command::new("bash")
        .current_dir(&p.dir)
        .args([
            "--noprofile",
            "--norc",
            "-c",
            r#"
source ./completion.bash || exit 1
suggests() {
    COMP_WORDS=(easypp "$1" "$2")
    COMP_CWORD=2
    _easypp easypp "$2" "$1"
    [[ " ${COMPREPLY[*]} " == *" $2 "* ]]
}
suggests new --example && ! suggests new --release &&
suggests build --release && ! suggests run --kernel-build &&
suggests run --backend && ! suggests completions --linkage
"#,
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn completion_output_errors_are_reported_without_panicking() {
    let out = Command::new(easypp())
        .args(["completions", "bash"])
        .stdout(fs::File::options().write(true).open("/dev/full").unwrap())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(
        text(&out).contains("cannot write completions"),
        "{}",
        text(&out)
    );
}

#[test]
fn unambiguous_command_prefixes_preserve_the_full_commands() {
    let p = Project::new("prefixes");
    assert_eq!(p.ok(&["r", "--help"]), p.ok(&["run", "--help"]));
    assert_eq!(
        p.ok(&["deps", "i", "--help"]),
        p.ok(&["deps", "install", "--help"])
    );
    assert_eq!(p.run(&["c", "--help"]).status.code(), Some(2));
}

#[test]
fn sources_outside_src_are_pointed_to_src_bin() {
    let project = Project::temporary("misplaced");
    project.write("main.c", "int main(void) { return 0; }\n");
    let run = |args: &[&str]| {
        let out = Command::new(easypp())
            .args(args)
            .current_dir(&project.dir)
            .output()
            .unwrap();
        assert!(!out.status.success());
        text(&out)
    };
    let advice = "Move the file with main() into src/bin/ to make it a program. Found main.c.";
    assert!(run(&["run"]).contains(advice));

    // A library makes this a project, but it still has no program.
    project.write("src/libs/one/one.c", "int one(void) { return 1; }\n");
    for args in [&["run"][..], &["run", "main"]] {
        let message = run(args);
        assert!(message.contains("there is nothing to run"), "{message}");
        assert!(message.contains(advice), "{message}");
    }
}

const MAIN: &str = "int main() { return 0; }\n";

/// Runs easypp in a new project with these files and returns what it prints.
fn explain(name: &str, args: &[&str], files: &[(&str, &str)]) -> String {
    let project = Project::temporary(name);
    for (path, text) in files {
        project.write(path, text);
    }
    let out = Command::new(easypp())
        .args(args)
        .current_dir(&project.dir)
        .output()
        .unwrap();
    text(&out)
}

#[test]
fn misplaced_folders_and_file_names_are_explained() {
    let main = "src/bin/main.cpp";
    for (args, files, expected) in [
        (
            &["run"][..],
            &[("src/main.cpp", MAIN)][..],
            "into src/bin/ to make it a program. Found src/main.cpp.",
        ),
        (
            &["run"],
            &[("src/bin/main.cpp.txt", MAIN)],
            "Found src/bin/main.cpp.txt.",
        ),
        (
            &["run"],
            &[("src/bin/main.hip", MAIN)],
            "Found src/bin/main.hip. HIP is not supported yet.\n",
        ),
        (
            &["test"],
            &[(main, MAIN), ("tests/one.cpp", MAIN)],
            "Found sources in tests. Easypp looks for them in src/tests",
        ),
        (
            &["test", "--list"],
            &[(main, MAIN), ("src/test/one.cpp", MAIN)],
            "Found sources in src/test.",
        ),
        (
            &["run"],
            &[
                (main, "#include \"score/score.hpp\"\nint main() {}\n"),
                ("src/lib/score/score.hpp", "int score();\n"),
                ("src/lib/score/score.cpp", "int score() { return 0; }\n"),
            ],
            "Found sources in src/lib. Easypp looks for them in src/libs",
        ),
        (
            &["run"],
            &[
                (main, MAIN),
                ("src/bin/helper.cpp", "int help() { return 0; }\n"),
            ],
            "src/bin/helper.cpp has no main().",
        ),
    ] {
        let message = explain("folders", args, files);
        assert!(message.contains(expected), "{expected}\n{message}");
    }
    let programs = explain(
        "programs",
        &["run"],
        &[(main, MAIN), ("src/bin/other.cpp", MAIN)],
    );
    assert!(programs.contains("several programs exist"), "{programs}");
    assert!(!programs.contains("has no main()"), "{programs}");
}

#[cfg(target_os = "linux")]
#[test]
fn misspelled_headers_are_explained() {
    for (source, include, expected) in [
        (
            "main.cpp",
            "<iostrem>",
            "Headers with a similar name: iostream",
        ),
        ("main.c", "<iostream>", "Rename the file to .cpp"),
        (
            "main.cpp",
            "\"scroe/score.hpp\"",
            "Headers with a similar name: score/score.hpp.",
        ),
        (
            "main.cpp",
            "\"score/score.h\"",
            "'score/score.h' does not exist, but src/libs/score/score.hpp does",
        ),
        (
            "main.cpp",
            "\"score/Score.hpp\"",
            "src/libs/score/score.hpp does. Upper and lower case must match",
        ),
        (
            "main.cpp",
            "\"score\\score.hpp\"",
            "write '/' between folders, not '\\': #include \"score/score.hpp\"",
        ),
        (
            "main.cpp",
            "<nosuchlib/thing.hpp>",
            "'nosuchlib/thing.hpp' is not part of the project",
        ),
    ] {
        let message = explain(
            "headers",
            &["run", "--no-provision"],
            &[
                (
                    &format!("src/bin/{source}"),
                    &format!("#include {include}\nint main(void) {{ return 0; }}\n"),
                ),
                ("src/libs/score/score.hpp", "int score();\n"),
            ],
        );
        assert!(message.contains(expected), "{expected}\n{message}");
    }
}

#[test]
fn hints_ignore_excluded_sources_and_documentation() {
    let project = Project::temporary("hint-inputs");
    project
        .write(
            "easypp.conf",
            r#"exclude = ["src/libs/old", "src/libs/api/answer.hpp"]"#,
        )
        .write("src/libs/api/answer.hpp", "int answer();\n")
        .write("src/libs/old/answer.hpp", "int answer();\n")
        .write("src/libs/old/answer.cpp", "int answer() { return 1; }\n")
        .write("src/libs/api/README.md", "int answer();\n")
        .write("src/libs/api/api.hpp", "int answer();\n")
        .write(
            "src/bin/check.cpp",
            "#include <answer.hpp>\nint main() { return answer(); }\n",
        );
    let missing = project.fails(&["build", "--release"]);
    assert!(missing.contains("answer.hpp"), "{missing}");
    assert!(
        !missing.contains("src/libs/old/answer.hpp")
            && !missing.contains("library 'old'")
            && !missing.contains("library 'api'"),
        "{missing}"
    );

    project.write(
        "src/bin/check.cpp",
        "#include <api/api.hpp>\nint main() { return answer(); }\n",
    );
    let link = project.fails(&["build", "--release"]);
    assert!(
        link.contains("is declared in src/libs/api/api.hpp but no .cpp file defines it"),
        "{link}"
    );
}

#[test]
fn functions_in_the_wrong_file_are_explained() {
    let main = (
        "src/bin/main.cpp",
        "#include \"help.hpp\"\nint main() { return help(); }\n",
    );
    let header = "#pragma once\nint help();\n";
    let body = "int help() { return 0; }\n";
    let caller = "#include \"help.hpp\"\nint other() { return help(); }\n";
    for (args, files, expected) in [
        (
            &["run", "main"][..],
            &[
                main,
                ("src/bin/help.hpp", header),
                ("src/bin/help.cpp", body),
            ][..],
            "Put both files in src/bin/main/, or make it a library in src/libs/help/",
        ),
        (
            &["test"],
            &[
                (
                    "src/tests/one.cpp",
                    "int help();\nint main() { return help(); }\n",
                ),
                (
                    "src/bin/app.cpp",
                    "int help() { return 0; }\nint main() { return help(); }\n",
                ),
            ],
            "that file belongs to another program. Move the function to a library",
        ),
        (
            &["run"],
            &[
                (
                    "src/bin/main.cpp",
                    "int help();\nint main() { return help(); }\n",
                ),
                ("src/libs/help.cpp", body),
            ],
            "Move the file and its header to src/libs/help/",
        ),
        (
            &["run"],
            &[("src/bin/app/a.cpp", MAIN), ("src/bin/app/b.cpp", MAIN)],
            "src/bin/app/a.cpp and src/bin/app/b.cpp both have a main()",
        ),
        (
            &["run"],
            &[
                (
                    "src/bin/main.cpp",
                    "#include \"help/help.hpp\"\nint main() { return help(); }\n",
                ),
                ("src/libs/help/help.hpp", header),
                (
                    "src/libs/help/help.cpp",
                    "int help() { return 0; }\nint main() { return help(); }\n",
                ),
            ],
            "src/libs/help/help.cpp is in a library, so it cannot have a main()",
        ),
        (
            &["run"],
            &[
                ("src/bin/app/main.cpp", main.1),
                ("src/bin/app/other.cpp", caller),
                (
                    "src/bin/app/help.hpp",
                    "#pragma once\nint help() { return 0; }\n",
                ),
            ],
            "src/bin/app/help.hpp defines 'help', so every file that includes it gets a copy",
        ),
    ] {
        let message = explain("functions", args, files);
        assert!(message.contains(expected), "{expected}\n{message}");
    }
}

#[test]
fn configuration_mistakes_are_explained() {
    let main = "src/bin/main.cpp";
    for (config, expected) in [
        (
            "[compile]\npath = \"src/bin\"\nflags = []\n",
            "Write the name in double brackets, such as [[compile]].",
        ),
        (
            "exclude = \"src/bin\"\n",
            "Write a list in square brackets, such as [\"first\", \"second\"].",
        ),
        (
            "[dependencies]\nfmt = \"11.0\"\n",
            "expected a table such as { path = \"../name\" }",
        ),
        (
            "[[compile]]\npath = \"src/bni\"\nflags = [\"-DX\"]\n",
            "the [[compile]] flags for src/bni apply to nothing",
        ),
        (
            "[[compile]]\npath = \"src/bin\"\nflags = [\"-DA -DB=1\"]\n",
            r#"easypp.conf: "-DA -DB=1" is a single compiler argument. Write each part in its own quotes: flags = ["-DA", "-DB=1"]"#,
        ),
        (
            "[[compile]]\npath = \"src/bin\"\nflags = [\"-I include\"]\n",
            r#"flags = ["-I", "include"]"#,
        ),
    ] {
        let message = explain("config", &["run"], &[(main, MAIN), ("easypp.conf", config)]);
        assert_eq!(
            message.matches(expected).count(),
            1,
            "{expected}\n{message}"
        );
    }
    let valid = "[[compile]]\npath = \"src/bin\"\n\
                 flags = [\"-DX\", \"-Imy folder\", \"-DT=\\\"a -b\\\"\", \"-DN=3 - 1\"]\n\
                 [[compile]]\npath = \"src/*/none\"\nflags = []\n";
    let message = explain(
        "config-valid",
        &["run"],
        &[(main, MAIN), ("easypp.conf", valid)],
    );
    assert!(!message.contains("apply to nothing"), "{message}");
    assert!(!message.contains("single compiler argument"), "{message}");
    assert!(!message.contains("is not used"), "{message}");

    for name in ["easypp.toml", "easypp.conf.txt"] {
        let files = [(main, MAIN), (name, "version = \"1.0\"\n")];
        let message = explain("config-name", &["run"], &files);
        let expected = format!("{name} is not used. Rename it to easypp.conf");
        assert_eq!(message.matches(&expected).count(), 1, "{message}");
        // Another tool may own a file beside the real settings.
        let files = [(main, MAIN), (name, ""), ("easypp.conf", "")];
        let message = explain("config-name-both", &["run"], &files);
        assert!(!message.contains("is not used"), "{message}");
    }

    let message = explain("no-version", &["deps", "add", "fmt"], &[(main, MAIN)]);
    assert!(message.contains("need a name and a version"), "{message}");
}

#[test]
fn headers_outside_the_libraries_are_explained() {
    let message = explain(
        "include-folder",
        &["run", "--no-provision"],
        &[
            (
                "src/bin/main.cpp",
                "#include \"easypp_own.hpp\"\nint main() { return 0; }\n",
            ),
            ("include/easypp_own.hpp", "int own();\n"),
        ],
    );
    assert!(
        message.contains("is at include/easypp_own.hpp, where easypp does not look"),
        "{message}"
    );
}

#[test]
fn a_full_disk_is_explained_and_new_projects_can_be_repeated() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::temporary("full-disk");
    fs::create_dir(&p.dir).unwrap();
    // Every write to a file fails, without filling a real disk.
    let limited = |args: &str| {
        let out = Command::new("sh")
            .args([
                "-c",
                &format!("trap '' XFSZ; ulimit -f 0; exec \"$0\" {args}"),
            ])
            .arg(easypp())
            .current_dir(&p.dir)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(text(&out).contains("cannot write"), "{}", text(&out));
    };
    limited("new app");
    assert!(!p.exists("app"));
    p.ok(&["new", "app"]);

    p.write("notes.txt", "mine");
    limited("new .");
    assert!(p.exists("notes.txt") && !p.exists("src"));
    p.ok(&["new", "."]);

    p.write(
        "tools/full",
        "#!/bin/sh\n\
         case \" $* \" in *\" $FULL \"*)\n\
         [ -z \"$DEBUGINFOD_URLS\" ] || echo 'would download debug files' >&2\n\
         echo 'fatal error: error in backend: IO failure on output stream: No space left on device' >&2\n\
         echo 'PLEASE submit a bug report' >&2\n\
         exit 1;; esac\n\
         exec c++ \"$@\"\n",
    );
    let compiler = p.dir.join("tools/full");
    fs::set_permissions(&compiler, fs::Permissions::from_mode(0o755)).unwrap();
    for (step, failing) in [("compile", "-c"), ("link", "build/release/bin/hello")] {
        let out = text(
            &Command::new(easypp())
                .args(["build", "--release"])
                .current_dir(&p.dir)
                .env("CXX", &compiler)
                .env("FULL", failing)
                .env("CCACHE_DISABLE", "1")
                .env("DEBUGINFOD_URLS", "https://debuginfod.invalid")
                .output()
                .unwrap(),
        );
        assert_eq!(
            out.matches("help: there is no space left").count(),
            1,
            "{step}: {out}"
        );
        assert!(!out.contains("would download"), "{step}: {out}");
        assert!(!out.contains("help: easypp inferred"), "{step}: {out}");
    }
}
