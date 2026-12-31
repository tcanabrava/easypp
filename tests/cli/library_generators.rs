use super::support::{Project, have, text};
use std::{fs, process::Command};

const SCRIPT: &str = "sdk/share/mylang/easypp.lua";
const RULE: &str = r#"generator {
  name = "mylangc",
  files = "*.mylang",
  outputs = { "{stem}.mylang.h", "{stem}.mylang.c" },
  depfile = "{stem}.d",
  packages = { "mylang" },
  command = { "{bindir}/mylangc", "{input}", "{output1}", "{output2}", "{depfile}" },
}
"#;

/// A project next to an installed library whose compiler turns `name value`
/// or `import file` into a C function. The generated code needs the library.
fn project(name: &str) -> Project {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::temporary(name);
    let compiler = "sdk/bin/mylangc";
    p.write(
        compiler,
        r#"#!/bin/sh
set -e
read -r name value < "$1"
printf '%s:' "$2" > "$4"
if [ "$name" = import ]; then
    file="${1%/*}/$value"
    printf ' %s' "$file" >> "$4"
    read -r name value < "$file"
fi
echo "int $name(void);" > "$2"
printf '#include "%s"\n#include <mylang/runtime.h>\nint %s(void) { return MYLANG(%s); }\n' \
    "${2##*/}" "$name" "$value" > "$3"
"#,
    )
    .write(
        "sdk/include/mylang/runtime.h",
        "#pragma once\n#define MYLANG(x) (x)\n",
    )
    .write(
        "sdk/lib/pkgconfig/mylang.pc",
        "prefix=${pcfiledir}/../..\nbindir=${prefix}/bin\n\
         easypp_generator=${prefix}/share/mylang/easypp.lua\n\
         Name: mylang\nDescription: language\nVersion: 1\nCflags: -I${prefix}/include\n",
    )
    .write(SCRIPT, RULE)
    .write(
        "easypp.conf",
        "pkg_config_prefix = \"sdk\"\ngenerators = [\"mylang\"]\n",
    )
    .write(
        "src/libs/words/answer.mylang",
        "import ../../../data/answer.txt\n",
    )
    .write("data/answer.txt", "answer 42\n")
    .write(
        "src/bin/demo/main.c",
        "#include <stdio.h>\n#include <words/words.h>\n#include \"local.mylang.h\"\n\
         int main(void) { printf(\"%d %d\\n\", answer(), local()); }\n",
    )
    .write("src/bin/demo/local.mylang", "local 7\n")
    .write("src/libs/words/words.h", "#include \"answer.mylang.h\"\n");
    fs::set_permissions(p.dir.join(compiler), fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[test]
fn a_library_supplies_the_generator_for_its_files() {
    if !have("pkg-config") {
        return;
    }
    let p = project("library-generator");
    let first = p.ok(&["run", "--release"]);
    for expected in [
        "Generating mylangc src/libs/words/answer.mylang",
        "Generating mylangc src/bin/demo/local.mylang",
        "42 7",
    ] {
        assert!(first.contains(expected), "{first}");
    }
    assert!(!p.ok(&["build", "--release"]).contains("Generating"));
    assert!(
        p.ok(&["info"])
            .contains("mylangc src/bin/demo/local.mylang")
    );

    // The compiler reports the files it reads.
    p.write("data/answer.txt", "answer 43\n");
    let changed = p.ok(&["run", "--release"]);
    assert!(changed.contains("43 7"), "{changed}");
    assert!(!changed.contains("mylangc src/bin/demo"), "{changed}");

    // A new version of the library can describe another command.
    p.ok(&["build", "--release", "--report"]);
    let frozen = [
        "build",
        "--release",
        "--frozen",
        "build/release/build-report.json",
    ];
    p.ok(&frozen);
    p.write(SCRIPT, &RULE.replace("{stem}.d", "{stem}.deps"));
    let rejected = p.fails(&frozen);
    assert!(rejected.contains("library_generators"), "{rejected}");
    let updated = p.ok(&["build", "--release"]);
    assert!(updated.contains("mylangc src/bin/demo"), "{updated}");

    // Without the declaration, the installed script has no effect.
    p.write("easypp.conf", "pkg_config_prefix = \"sdk\"\n");
    assert!(!p.fails(&["build", "--release"]).contains("mylangc"));
    // A library of the project can declare what it needs.
    p.write("src/libs/words/easypp.conf", "generators = [\"mylang\"]\n");
    assert!(p.ok(&["run", "--release"]).contains("43 7"));
}

#[test]
fn installed_and_exported_projects_use_the_generator_of_a_library() {
    if !["pkg-config", "cmake", "ninja"].into_iter().all(have) {
        return;
    }
    let p = project("library-generator-export");
    let prefix = p.dir.join("installed");
    p.ok(&["install", "--release", "--prefix", prefix.to_str().unwrap()]);
    assert!(p.exists("installed/include/words/answer.mylang.h"));

    p.ok(&["export-cmake"]);
    let sdk = p.dir.join("sdk");
    let lists = fs::read_to_string(p.dir.join("CMakeLists.txt")).unwrap();
    assert!(!lists.contains(sdk.to_str().unwrap()), "{lists}");
    let cmake = |args: &[&str]| {
        let output = Command::new("cmake")
            .args(args)
            .current_dir(&p.dir)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
        text(&output)
    };
    cmake(&["-S", ".", "-B", "out", "-G", "Ninja"]);
    let run = || {
        cmake(&["--build", "out"]);
        text(&Command::new(p.dir.join("out/demo")).output().unwrap())
    };
    assert_eq!(run().trim(), "42 7");
}

#[test]
fn a_script_decides_per_file_with_lua() {
    if !have("pkg-config") {
        return;
    }
    let p = project("library-generator-lua");
    p.write(
        SCRIPT,
        r#"local function describe(file)
  if file.read():match("^skip") then return nil end
  return { outputs = { file.stem .. ".mylang.h", file.stem .. ".mylang.c" } }
end
generator {
  files = { "*.mylang" },
  describe = describe,
  depfile = "{stem}.d",
  packages = "mylang",
  command = { "{bindir}/mylangc", "{input}", "{output1}", "{output2}", "{depfile}" },
}
"#,
    )
    .write("src/bin/demo/notes.mylang", "skip this\n");
    let output = p.ok(&["run", "--release"]);
    assert!(output.contains("42 7"), "{output}");
    assert!(!output.contains("notes.mylang"), "{output}");
}

#[test]
fn problems_with_a_library_generator_name_the_library_and_script() {
    if !have("pkg-config") {
        return;
    }
    let p = project("library-generator-errors");
    let conf = "pkg_config_prefix = \"sdk\"\ngenerators = [\"other\"]\n";
    p.write("easypp.conf", conf);
    let error = p.fails(&["build"]);
    assert!(error.contains("pkg-config cannot find other"), "{error}");
    p.write(
        "sdk/lib/pkgconfig/other.pc",
        "Name: other\nDescription: x\nVersion: 1\n",
    );
    let error = p.fails(&["build"]);
    assert!(
        error.contains("other.pc does not set easypp_generator"),
        "{error}"
    );

    p.write("easypp.conf", &conf.replace("other", "mylang"));
    let error = p.fails(&["build", "--target", "x86_64-linux-musl"]);
    assert!(error.contains("not available for cross targets"), "{error}");
    for (from, to, expected) in [
        (
            "mylangc\",\n",
            "x\",\n  input = 1,\n",
            "unknown field 'input'",
        ),
        (
            "{bindir}/mylangc",
            "{bindir}/none",
            "/bin/none does not exist",
        ),
        (
            "{bindir}/mylangc",
            "no-such-tool",
            "no-such-tool is not on PATH",
        ),
        ("{output2}", "{output3}", "unknown placeholder {output3}"),
        (
            "{stem}.d",
            "../{stem}.d",
            "must be a path inside the output folder",
        ),
        (
            "{ \"mylang\" }",
            "{ \"absent\" }",
            "needs the absent development package",
        ),
        ("generator {", "generator {{", "easypp.lua:"),
        (RULE, "io.open('x')", "global 'io'"),
        (RULE, "", "the script declares no generator"),
    ] {
        p.write(SCRIPT, &RULE.replacen(from, to, 1));
        let error = p.fails(&["build"]);
        assert!(error.contains(expected), "{expected}: {error}");
        assert!(error.contains("mylang"), "{error}");
        assert!(!error.contains("traceback"), "{error}");
    }
}
