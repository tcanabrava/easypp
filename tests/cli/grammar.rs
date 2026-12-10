use super::support::*;

#[test]
fn flex_and_bison_build_and_regenerate_an_expression_parser() {
    if !have("flex") || !have("bison") {
        return;
    }
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/flex-bison");
    let p = Project::copy_example(&example);
    let output = p.ok(&["run", "--release"]);
    assert!(output.contains("flex src/libs/calc/scanner.l"), "{output}");
    assert!(output.contains("bison src/libs/calc/parser.y"), "{output}");
    assert!(output.lines().any(|line| line == "42"), "{output}");
    assert!(p.ok(&["test", "--release"]).contains("1 passed; 0 failed"));
    assert!(!p.ok(&["build", "--release"]).contains("Generating"));

    let header = "build/release/gen/libs/calc/grammar/parser.tab.h";
    p.remove(header);
    let output = p.ok(&["build", "--release"]);
    assert!(output.contains("bison src/libs/calc/parser.y"), "{output}");
    assert!(p.exists(header));
    assert!(!output.contains("flex src/libs/calc/scanner.l"), "{output}");

    let parser = "src/libs/calc/parser.y";
    let rules = fs::read_to_string(p.dir.join(parser)).unwrap();
    p.write(parser, &rules.replace("$1 + $3", "$1 * $3"));
    let output = p.ok(&["run", "--release"]);
    assert!(output.lines().any(|line| line == "440"), "{output}");

    if have("cmake") && have("ninja") {
        p.write(parser, &rules);
        p.ok(&["export-cmake"]);
        let cmake = |args: &[&str]| {
            let output = Command::new("cmake")
                .args(args)
                .current_dir(&p.dir)
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", text(&output));
        };
        cmake(&[
            "-S",
            ".",
            "-B",
            "build-cmake",
            "-G",
            "Ninja",
            "-DCMAKE_BUILD_TYPE=Release",
        ]);
        cmake(&["--build", "build-cmake"]);
        let tests = Command::new("ctest")
            .args(["--test-dir", "build-cmake", "--output-on-failure"])
            .current_dir(&p.dir)
            .output()
            .unwrap();
        assert!(tests.status.success(), "{}", text(&tests));
    }
}
