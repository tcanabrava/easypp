use super::support::*;

#[test]
fn grammar_include_rules_discover_libraries_through_a_local_header() {
    if !have("flex") {
        return;
    }
    let project = Project::temporary("grammar-includes");
    project
        .write("easypp.conf", "[[compile]]\npath = 'src/bin/demo/lexer.l'\nflags = ['@search.rsp']\n")
        .write("search.rsp", "--include-directory=extra\n")
        .write("src/bin/demo/lexer.l", "%option noyywrap\n%{\n#include <bridge.h>\n%}\n%%\n. ;\n%%\nint main(void) { return answer() != 42; }\n")
        .write("extra/bridge.h", "#include <calc/calc.h>\n")
        .write("src/libs/calc/calc.h", "int answer(void);\n")
        .write("src/libs/calc/calc.c", "int answer(void) { return 42; }\n")
        .write("other/bridge.h", "#include <next/next.h>\n#define answer next_answer\n")
        .write("src/libs/next/next.h", "int next_answer(void);\n")
        .write("src/libs/next/next.c", "int next_answer(void) { return 42; }\n");
    project.ok(&["run", "--release"]);
    project.write("search.rsp", "-Iother\n");
    project.ok(&["run", "--release"]);

    // The .l input generates C, so CFLAGS precedes the scoped -Iother.
    project
        .write("other/bridge.h", "#error scoped path came first\n")
        .write(".env", "CFLAGS=-Iextra\nCXXFLAGS=-Iother\n");
    project.ok(&["run", "--release"]);
}

#[cfg(target_os = "linux")]
#[test]
fn grammars_can_be_in_a_folder_with_another_encoding() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    if !have("flex") {
        return;
    }
    let p = Project::temporary("grammar-encoding");
    let folder = p.dir.join(OsStr::from_bytes(b"src/bin/demo/raw-\xff"));
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("lexer.l"),
        "%option noyywrap noinput nounput\n%%\n. ;\n%%\nint main(void) { return 0; }\n",
    )
    .unwrap();
    assert!(p.ok(&["run", "--release"]).contains("Generating flex"));
}

#[test]
fn frozen_build_checks_the_grammar_rule_and_its_response_files() {
    use std::os::unix::fs::symlink;
    if !have("flex") {
        return;
    }
    let project = Project::temporary("grammar-report");
    let config = |extra: &str| {
        format!(
            "[[compile]]\npath = 'src/bin/demo/lexer.l'\nflags = ['@flags.rsp', '-Icurrent'{extra}]\n"
        )
    };
    project
        .write(
            "src/bin/demo/lexer.l",
            "%option noyywrap\n%%\n. ;\n%%\nint main(void) { return CHOICE; }\n",
        )
        .write("easypp.conf", &config(""))
        .write("flags.rsp", "@nested.rsp\n")
        .write("nested.rsp", "-DCHOICE=1\n")
        .write("first/sdk.h", "")
        .write("second/sdk.h", "");
    let link = project.dir.join("current");
    symlink("first", &link).unwrap();
    project.ok(&["build", "--release", "--report"]);
    let frozen = [
        "build",
        "--release",
        "--frozen",
        "build/release/build-report.json",
    ];
    project.ok(&frozen);
    let rejected = |field: &str| {
        let message = project.fails(&frozen);
        assert!(
            message.contains(field) && !message.contains("Compiling"),
            "{message}"
        );
    };
    project.write("nested.rsp", "-DCHOICE=2\n");
    rejected("response_files");
    project.write("nested.rsp", "-DCHOICE=1\n");
    fs::remove_file(&link).unwrap();
    symlink("second", &link).unwrap();
    rejected("redirected_search_paths");
    fs::remove_file(&link).unwrap();
    symlink("first", &link).unwrap();
    project.write("easypp.conf", &config(", '-DEXTRA'"));
    rejected("source_compile_flags");
}

#[test]
fn generated_parser_cannot_override_the_package_abi() {
    if !have("flex") || !have("pkg-config") {
        return;
    }
    let p = Project::temporary("grammar-abi");
    p.write("src/bin/demo/use.c", "#include <choicesdk/codec.h>\n")
        .write("src/bin/demo/lexer.l", "%option noyywrap\n%%\n. ;\n%%\nint main(void) { return 0; }\n")
        .write("sdk/include/choicesdk/codec.h", "int sdk(void);\n")
        .write("sdk/pc/choicesdk.pc", "Name: choicesdk\nDescription: enum ABI\nVersion: 1\nCflags: -I${pcfiledir}/../include -fshort-enums\n")
        .write("easypp.conf", "[[compile]]\npath = 'src/bin/demo/lexer.l'\nflags = ['@flags.rsp']\n")
        .write("flags.rsp", "-fno-short-enums\n");
    let out = Command::new(easypp())
        .current_dir(&p.dir)
        .env("PKG_CONFIG_PATH", p.dir.join("sdk/pc"))
        .args(["build", "--release"])
        .output()
        .unwrap();
    let message = text(&out);
    assert!(!out.status.success(), "{message}");
    for expected in [
        "incompatible ABI settings",
        "choicesdk",
        "lexer.l",
        "-fno-short-enums",
    ] {
        assert!(message.contains(expected), "{message}");
    }
    assert!(!message.contains("Compiling"), "{message}");
}

#[test]
fn export_checks_compile_rules_on_grammar_inputs_before_writing_files() {
    if !have("flex") {
        return;
    }
    let project = Project::temporary("grammar-options");
    project
        .write("src/bin/demo/main.c", "int main(void) {}\n")
        .write("src/bin/demo/lexer.l", "%option noyywrap\n%%\n. ;\n%%\n")
        .write(
            "easypp.conf",
            "[[compile]]\npath = 'src/bin/demo/lexer.l'\nflags = ['-DLEX=foo;bar']\n",
        );
    let error = project.fails(&["export-cmake"]);
    assert!(
        error.contains("cannot export \"-DLEX=foo;bar\" as a literal CMake argument"),
        "{error}"
    );
    assert!(!project.exists("CMakeLists.txt"));
}

#[test]
fn flex_and_bison_build_and_regenerate_an_expression_parser() {
    if !have("flex") || !have("bison") {
        return;
    }
    let example = example_path("default/flex-bison/flex-bison");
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

#[test]
fn cpp_flex_and_bison_restore_a_missing_location_header() {
    if !have("flex") || !have("bison") {
        return;
    }
    let p = Project::temporary("cpp grammar");
    p.write(
        "src/bin/parse/scanner.lpp",
        r#"%option noyywrap
%{
#include <cstdlib>
%}
%%
[0-9]+      return std::atoi(YYText());
[ \t\n]+    ;
.           return -1;
%%
"#,
    )
    .write(
        "src/bin/parse/parser.ypp",
        r#"%skeleton "lalr1.cc"
%locations
%define api.value.type {int}
%parse-param { yyFlexLexer& scanner } { int& result }
%lex-param { yyFlexLexer& scanner }
%code requires { class yyFlexLexer; }
%code {
#include <FlexLexer.h>
static int yylex(int* value, yy::parser::location_type*, yyFlexLexer& scanner) {
    *value = scanner.yylex();
    return *value > 0 ? yy::parser::token::VALUE : *value;
}

}
%token VALUE
%%
start: VALUE { result = $1; };
%%
void yy::parser::error(const location_type&, const std::string&) {}
"#,
    )
    .write(
        "src/bin/parse/other.ypp",
        r#"%require "3.2"
%define api.namespace {other}
%locations
%define api.location.file "other_location.hh"
%code {
static int yylex(other::parser::semantic_type*, other::parser::location_type*) { return 0; }
}
%%
input: %empty ;
%%
void other::parser::error(const location_type&, const std::string&) {}
"#,
    )
    .write(
        "src/bin/parse/main.cpp",
        r#"#include <other.tab.hpp>
#include <parser.tab.hpp>
#include <FlexLexer.h>
#include <sstream>

int main() {
    std::istringstream input("42");
    yyFlexLexer scanner(&input);
    int result = 0;
    return yy::parser(scanner, result).parse() || result != 42 || other::parser{}.parse();
}
"#,
    );
    let run = || p.ok(&["run", "--release", "-j4"]);
    assert!(run().contains("flex src/bin/parse/scanner.lpp"));
    let location = "build/release/gen/bin/parse/grammar/parser.bison/location.hh";
    assert!(p.exists(location));
    assert!(!run().contains("Generating"));
    p.remove(location);
    let regenerated = run();
    assert!(regenerated.contains("bison src/bin/parse/parser.ypp"));
    assert!(!regenerated.contains("Generating flex"));
    assert!(p.exists(location));

    if have("cmake") && have("ninja") {
        p.ok(&["export-cmake"]);
        let other_path = "src/bin/parse/other.ypp";
        let grammar = fs::read_to_string(p.dir.join(other_path)).unwrap();
        for (dir, generator) in [("build-ninja", "Ninja"), ("build-make", "Unix Makefiles")] {
            if generator == "Unix Makefiles" && !have("make") {
                continue;
            }
            configure_cmake(&p, dir, generator);
            let build = || cmake(&p, &["--build", dir, "--target", "parse", "-j4"]);
            assert!(build().contains("Generating Bison parser"));
            run_binary(&p, dir, "parse");
            let unchanged = build();
            assert!(
                !unchanged.contains("Generating Bison parser"),
                "{unchanged}"
            );
            assert!(!unchanged.contains("Building CXX object"), "{unchanged}");

            let generated = format!("{dir}/src/bin/parse/easypp-grammar/parse");
            let first = format!("{generated}/parser.bison/location.hh");
            let second = format!("{generated}/other.bison/other_location.hh");
            assert!(p.exists(&first));
            assert!(p.exists(&second));
            p.remove(&second);
            let regenerated = build();
            let generated_parsers: Vec<_> = regenerated
                .lines()
                .filter(|line| line.contains("Generating Bison parser from"))
                .collect();
            assert_eq!(generated_parsers.len(), 1, "{regenerated}");
            assert!(
                generated_parsers[0].ends_with("/other.ypp"),
                "{regenerated}"
            );
            assert!(p.exists(&second));
            run_binary(&p, dir, "parse");

            p.write(
                other_path,
                &grammar.replace("other_location.hh", "new_location.hh"),
            );
            assert!(build().contains("Generating Bison parser from"));
            assert!(!p.exists(&second));
            assert!(p.exists(&format!("{generated}/other.bison/new_location.hh")));
            run_binary(&p, dir, "parse");
            p.write(other_path, &grammar);
        }
    }
}

#[test]
fn c_grammar_skeletons_build_as_cpp_with_a_reentrant_scanner_header() {
    if !have("flex") || !have("bison") {
        return;
    }
    let p = Project::temporary("reentrant-cpp-grammar");
    p.write(
        "src/bin/check/scanner.lpp",
        r#"%option reentrant noyywrap
%{
#include <string>
%}
%%
. return static_cast<int>(std::string(yytext).size());
%%
"#,
    )
    .write(
        "src/bin/check/parser.ypp",
        r#"%language "c"
%{
#include <string>
static int yylex() { return static_cast<int>(std::string{}.size()); }
static void yyerror(const char*) {}
%}
%%
input: %empty ;
%%
"#,
    )
    .write(
        "src/bin/check/main.cpp",
        r#"#include <parser.tab.hpp>
#include <scanner.lex.hpp>

int main() {
    yyscan_t scanner{};
    if (yylex_init(&scanner)) {
        return 1;
    }
    yy_scan_string("x", scanner);
    const int token = yylex(scanner);
    yylex_destroy(scanner);
    return token != 1 || yyparse() != 0;
}
"#,
    );
    let run = || p.ok(&["run", "--release", "-j4"]);
    assert!(run().contains("Generating flex"));
    let header = "build/release/gen/bin/check/grammar/scanner.lex.hpp";
    assert!(p.exists(header));
    assert!(!run().contains("Generating"));
    p.remove(header);
    assert!(run().contains("Generating flex"));
    assert!(p.exists(header));

    if have("cmake") && have("ninja") {
        p.ok(&["export-cmake"]);
        configure_cmake(&p, "build-cmake", "Ninja");
        let build = || cmake(&p, &["--build", "build-cmake"]);
        build();
        run_binary(&p, "build-cmake", "check");
        let header = "build-cmake/src/bin/check/easypp-grammar/check/scanner.lex.hpp";
        p.remove(header);
        assert!(build().contains("Generating easypp-grammar/check/scanner.lex.cpp"));
        assert!(p.exists(header));
    }
}

fn configure_cmake(p: &Project, dir: &str, generator: &str) {
    cmake(
        p,
        &[
            "-S",
            ".",
            "-B",
            dir,
            "-G",
            generator,
            "-DCMAKE_BUILD_TYPE=Release",
        ],
    );
}

fn cmake(p: &Project, args: &[&str]) -> String {
    let output = Command::new("cmake")
        .args(args)
        .current_dir(&p.dir)
        .env("CC", "clang")
        .env("CXX", "clang++")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "cmake {args:?}:\n{}",
        text(&output)
    );
    text(&output)
}

fn run_binary(p: &Project, dir: &str, name: &str) {
    let output = Command::new(p.dir.join(dir).join(name)).output().unwrap();
    assert!(output.status.success(), "{}", text(&output));
}
