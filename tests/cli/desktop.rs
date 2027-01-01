use super::support::*;

#[test]
#[ignore = "requires Qt 6 base development tools"]
fn vendored_moc_headers_are_generated_by_their_owner_only_when_reached() {
    let p = Project::temporary("vendor-moc");
    p.write("src/thirdparty/widgets/include/widget.hpp",
        "#pragma once\n#include <QObject>\nclass Widget : public QObject {\n    Q_OBJECT\n};\n")
        .write("src/thirdparty/widgets/include/unused.hpp",
        "#include <QObject>\n#error unused adapter\nclass Unused : public QObject {\n    Q_OBJECT\n};\n")
        .write("src/bin/demo.cpp", "int main() {}\n");
    let moc = "build/release/gen/libs/widgets/moc_widget.cpp";
    assert!(!p.ok(&["info"]).contains("Qt6Core"));
    for include in [
        "#include <widget.hpp>",
        "#define WIDGET <widget.hpp>\n#include WIDGET",
    ] {
        p.write(
            "src/bin/demo.cpp",
            &format!("{include}\nint main() {{ Widget w; }}\n"),
        );
        p.ok(&["run", "--release"]);
        assert!(p.exists(moc));
        assert!(!p.exists("build/release/gen/libs/widgets/moc_unused.cpp"));
        p.write("src/bin/demo.cpp", "int main() {}\n");
        p.ok(&["build", "--release"]);
        assert!(!p.exists(moc));
    }
}

#[test]
#[ignore = "requires Qt 6 base development tools"]
fn moc_header_rules_discover_libraries_used_by_slots() {
    let project = Project::temporary("moc-includes");
    project
        .write("easypp.conf", "[[compile]]\npath = 'src/bin/demo/window.hpp'\nflags = ['-Iextra']\n")
        .write("extra/bridge.h", "#include <calc/calc.h>\n")
        .write("src/libs/calc/calc.h", "int answer();\n")
        .write("src/libs/calc/calc.cpp", "int answer() { return 42; }\n")
        .write("src/bin/demo/main.cpp", "int main() {}\n")
        .write(
            "src/bin/demo/window.hpp",
            "#pragma once\n#include <QObject>\n#include <bridge.h>\nclass Window : public QObject {\n    Q_OBJECT\npublic Q_SLOTS:\n    int result() { return answer(); }\n};\n",
        );
    project.ok(&["run", "--release"]);

    // The generated C++ unit must use the same search order as discovery.
    project
        .write("preferred/bridge.h", "inline int answer() { return 21; }\n")
        .write("extra/bridge.h", "#error scoped path came first\n")
        .write(".env", "CXXFLAGS=-Ipreferred\n");
    project.ok(&["run", "--release"]);
}

#[test]
#[ignore = "requires Qt 6 base development tools"]
fn watch_and_frozen_build_follow_a_moc_headers_response_file() {
    let project = Project::temporary("moc-response");
    project
        .write("src/libs/demo/demo.hpp", "#pragma once\n#include <QObject>\nclass Demo : public QObject {\n    Q_OBJECT\n#ifdef EXTRA\nQ_SIGNALS:\n    void extraSignal();\n#endif\n};\n")
        .write("easypp.conf", "[[compile]]\npath = 'src/libs/demo/demo.hpp'\nflags = ['@moc.rsp']\n")
        .write("moc.rsp", "-DEXTRA\n");
    project.ok(&["build", "--release", "--report"]);
    let generated = project.dir.join("build/release/gen/libs/demo/moc_demo.cpp");
    assert!(
        fs::read_to_string(&generated)
            .unwrap()
            .contains("extraSignal")
    );
    project.write("moc.rsp", "-UEXTRA\n");
    let message = project.fails(&[
        "build",
        "--release",
        "--frozen",
        "build/release/build-report.json",
    ]);
    assert!(
        message.contains("response_files") && !message.contains("Generating"),
        "{message}"
    );
    let mut watch = Watch::start(&project, Command::new(easypp()));
    let has_signal = |expected| {
        fs::read_to_string(&generated)
            .is_ok_and(|s| s.contains("extraSignal") == expected && s.contains("staticMetaObject"))
    };
    watch.until(|_| has_signal(false));
    project.write("moc.rsp", "-DEXTRA\n");
    watch.until(|_| has_signal(true));
}

#[test]
#[ignore = "requires Qt 6 base development tools"]
fn watch_regenerates_a_qt_resource_when_an_external_asset_changes() {
    let project = Project::temporary("watch-qrc-input");
    project
        .write("src/bin/demo/main.cpp", "int main() {}\n")
        .write(
            "src/bin/demo/media.qrc",
            r#"<RCC><qresource><file alias="banner">../../../banner.txt</file></qresource></RCC>"#,
        )
        .write("banner.txt", "first");
    let mut watch = Watch::start(&project, Command::new(easypp()));
    watch.until(|_| project.exists("compile_commands.json"));
    let generated = project.dir.join("build/release/gen/bin/demo/qrc_media.cpp");
    let before = fs::read(&generated).unwrap();
    project.write("banner.txt", "second version");
    watch.until(|log| {
        log.matches("Generating rcc").count() >= 2
            && fs::read(&generated).is_ok_and(|contents| !contents.is_empty() && contents != before)
    });
}

#[test]
#[ignore = "requires Qt 6 base development tools"]
fn cmake_checks_definitions_from_a_moc_only_library() {
    let project = Project::temporary("qt-moc-definitions");
    project
        .write(
            "src/libs/counter/counter.hpp",
            "#pragma once\n#include <QObject>\nclass Counter : public QObject {\n    Q_OBJECT\n};\n",
        )
        .write("easypp.conf", "[[compile]]\npath = 'src/libs/counter/counter.hpp'\nflags = ['-DCOUNT=one;two']\n");
    let error = project.fails(&["export-cmake"]);
    assert!(
        error.contains("cannot export \"-DCOUNT=one;two\" as a literal CMake argument"),
        "{error}"
    );
    assert!(!project.exists("CMakeLists.txt"));
}

#[test]
#[ignore = "requires Qt 6 base development tools"]
fn qt_rejects_two_writers_for_one_moc_file_before_generation() {
    let project = Project::temporary("qt-duplicate-output");
    project.write("src/bin/demo/main.cpp", "int main() {}\n");
    for name in ["Left", "Right"] {
        project.write(
            &format!("src/bin/demo/{name}/view.cpp"),
            &format!("#include <QObject>\nclass {name} : public QObject {{\n    Q_OBJECT\n}};\n#include \"view.moc\"\n"),
        );
    }
    let error = project.fails(&["build", "--release"]);
    for part in [
        "multiple generators",
        "view.moc",
        "Left/view.cpp",
        "Right/view.cpp",
    ] {
        assert!(error.contains(part), "{error}");
    }
    assert!(!error.contains("Generating moc"), "{error}");
}

#[test]
#[ignore = "requires Qt 6 base development tools"]
fn qt_moc_regenerates_when_plugin_metadata_changes() {
    let project = Project::temporary("qt-plugin-metadata");
    let metadata = "src/libs/demo/demo.json";
    project
        .write(metadata, r#"{"name":"before"}"#)
        .write(
            "src/libs/demo/plugin.h",
            r#"#include <QObject>
class Demo : public QObject {
    Q_OBJECT
    Q_PLUGIN_METADATA(IID "org.easypp.Demo" FILE "demo.json")
};
"#,
        )
        .write(
            "src/bin/check.cpp",
            r#"#include <QCoreApplication>
#include <QJsonObject>
#include <QPluginLoader>

int main(int argc, char **argv)
{
    QCoreApplication app(argc, argv);
    QPluginLoader plugin(QString::fromLocal8Bit(argv[1]));
    const auto name = plugin.metaData().value("MetaData").toObject().value("name").toString();
    return name != QString::fromLocal8Bit(argv[2]);
}
"#,
        );
    let plugin = project.dir.join("build/shared/release/lib/libdemo.so");
    let run = |expected: &str| {
        project.ok(&[
            "run",
            "--release",
            "--linkage",
            "shared",
            "--",
            plugin.to_str().unwrap(),
            expected,
        ])
    };
    assert!(run("before").contains("Generating moc src/libs/demo/plugin.h"));
    assert!(!run("before").contains("Generating moc"));
    project.write(metadata, r#"{"name":"after"}"#);
    assert!(run("after").contains("Generating moc src/libs/demo/plugin.h"));
}

#[cfg(unix)]
#[test]
fn gettext_catalogs_are_generated_available_to_tests_and_installed() {
    if !have("msgfmt") {
        return;
    }
    let p = Project::temporary("gettext");
    let catalog = "po/fr/hello.po";
    let compiled = "locale/fr/LC_MESSAGES/hello.mo";
    let source = r#"#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(void) {
    const char *data = getenv("XDG_DATA_DIRS");
    if (!data) return 1;
    size_t length = strcspn(data, ":");
    char path[4096];
    if (snprintf(path, sizeof(path), "%.*s/locale/fr/LC_MESSAGES/hello.mo",
            (int)length, data) >= (int)sizeof(path)) return 1;
    FILE *catalog = fopen(path, "rb");
    if (!catalog) return 1;
    unsigned char magic[4];
    size_t count = fread(magic, 1, sizeof(magic), catalog);
    fclose(catalog);
    return count != sizeof(magic) ||
        (memcmp(magic, "\xde\x12\x04\x95", 4) &&
         memcmp(magic, "\x95\x04\x12\xde", 4));
}
"#;
    p.write(catalog, "msgid \"hello\"\nmsgstr \"bonjour\"\n")
        .write("src/bin/check.c", source)
        .write("src/tests/check_catalog.c", source);
    let run = || p.ok(&["run", "--release"]);
    assert!(run().contains("Generating msgfmt"));
    assert!(!run().contains("Generating msgfmt"));
    assert!(p.ok(&["test", "--release"]).contains("1 passed; 0 failed"));
    let prefix = p.dir.join("prefix");
    p.ok(&["install", "--release", "--prefix", prefix.to_str().unwrap()]);
    assert!(prefix.join("share").join(compiled).is_file());

    if have("cmake") && have("ninja") {
        p.ok(&["export-cmake"]);
        run_cmake(
            &p,
            &[
                "-S",
                ".",
                "-B",
                "build-cmake",
                "-G",
                "Ninja",
                "-DCMAKE_BUILD_TYPE=Release",
                "-DCMAKE_INSTALL_LOCALEDIR=share/custom locale",
            ],
        );
        let build = |target| run_cmake(&p, &["--build", "build-cmake", "--target", target]);
        assert!(build("check_catalog").contains("LC_MESSAGES/hello.mo"));
        assert!(!build("check_catalog").contains("LC_MESSAGES/hello.mo"));
        let catalog_path = p.dir.join("build-cmake/share").join(compiled);
        assert!(catalog_path.is_file());
        let output = Command::new("ctest")
            .args(["--test-dir", "build-cmake", "--output-on-failure"])
            .current_dir(&p.dir)
            .env("XDG_DATA_DIRS", "/usr/local/share:/usr/share")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
        p.write(catalog, "msgid \"hello\"\nmsgstr \"salut\"\n");
        assert!(build("check").contains("LC_MESSAGES/hello.mo"));
        assert!(
            fs::read(catalog_path)
                .unwrap()
                .windows(5)
                .any(|bytes| bytes == b"salut")
        );
        let prefix = p.dir.join("cmake-prefix");
        run_cmake(
            &p,
            &[
                "--install",
                "build-cmake",
                "--prefix",
                prefix.to_str().unwrap(),
            ],
        );
        assert!(
            prefix
                .join("share/custom locale/fr/LC_MESSAGES/hello.mo")
                .is_file()
        );
    }

    for misplaced in ["po/fr.po", "po/fr/more/hello.po"] {
        p.write(misplaced, "msgid \"hello\"\nmsgstr \"salut\"\n");
        let error = p.fails(&["build", "--release"]);
        assert!(
            error.contains(&format!(
                "{misplaced}: should be in po/<locale>/<domain>.po"
            )),
            "{error}"
        );
        p.remove(misplaced);
    }
    p.remove(catalog);
    p.ok(&["build", "--release"]);
    assert!(
        !p.dir
            .join("build/release/gen/share")
            .join(compiled)
            .exists()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn upgrading_without_the_last_schema_preserves_the_shared_cache() {
    if !have("glib-compile-schemas") {
        return;
    }
    let p = Project::temporary("schema-upgrade");
    let schema = |id: &str| {
        format!(
            "<schemalist><schema id='org.example.{id}' path='/org/example/{id}/'/></schemalist>"
        )
    };
    p.write(
        "src/libs/units/units.hpp",
        "inline int units() { return 1; }\n",
    )
    .write("data/demo.gschema.xml", &schema("demo"))
    .write(
        "prefix/share/glib-2.0/schemas/other.gschema.xml",
        &schema("other"),
    );
    let prefix = p.dir.join("prefix");
    let schemas = prefix.join("share/glib-2.0/schemas");
    let install = || {
        let out = Command::new(easypp())
            .current_dir(&p.dir)
            .env_remove("DESTDIR")
            .args(["install", "--override", "--release", "--prefix"])
            .arg(&prefix)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
    };
    let contains = |id: &str| {
        fs::read(schemas.join("gschemas.compiled"))
            .unwrap()
            .windows(id.len())
            .any(|w| w == id.as_bytes())
    };
    install();
    assert!(contains("org.example.demo") && contains("org.example.other"));
    p.remove("data/demo.gschema.xml");
    install();
    assert!(!schemas.join("demo.gschema.xml").exists());
    assert!(!contains("org.example.demo") && contains("org.example.other"));

    // A leftover compiled cache must never become an owned file or package input.
    p.write("data/glib-2.0/schemas/gschemas.compiled", "stale");
    install();
    assert!(contains("org.example.other"));
    let removed = Command::new(easypp())
        .current_dir(&p.dir)
        .env_remove("DESTDIR")
        .args(["uninstall", "--prefix"])
        .arg(&prefix)
        .output()
        .unwrap();
    assert!(removed.status.success(), "{}", text(&removed));
    assert!(contains("org.example.other"));
    let staged = Command::new(easypp())
        .current_dir(&p.dir)
        .env("DESTDIR", p.dir.join("stage"))
        .args(["install", "--release", "--prefix", "/usr"])
        .output()
        .unwrap();
    assert!(staged.status.success(), "{}", text(&staged));
    assert!(!p.exists("stage/usr/share/glib-2.0/schemas/gschemas.compiled"));
}

#[cfg(target_os = "linux")]
#[test]
fn gsettings_schemas_work_in_programs_tests_and_installs() {
    if !have("glib-compile-schemas") || !have("pkg-config") {
        return;
    }
    let p = Project::temporary("gsettings");
    let schema = |id: &str, count: &str| {
        format!(
            "<schemalist><schema id='{id}' path='/org/example/{id}/'><key name='count' type='i'><default>{count}</default></key></schema></schemalist>\n"
        )
    };
    let cache = "build/release/gen/share/glib-2.0/schemas/gschemas.compiled";
    p.write("data/demo.gschema.xml", &schema("org.example.demo", "41"))
        .write(
            "src/bin/show.c",
            r#"#include <gio/gio.h>
int main(void) {
    GSettings *settings = g_settings_new("org.example.demo");
    g_print("count %d\n", g_settings_get_int(settings, "count"));
    g_object_unref(settings);
}
"#,
        )
        .write(
            "src/tests/change.c",
            r#"#define G_SETTINGS_ENABLE_BACKEND
#include <gio/gio.h>
#include <gio/gsettingsbackend.h>
int main(void) {
    GSettingsBackend *backend = g_settings_backend_get_default();
    GSettings *settings = g_settings_new("org.example.demo");
    gboolean memory = g_str_equal(G_OBJECT_TYPE_NAME(backend), "GMemorySettingsBackend");
    gboolean changed = memory && g_settings_set_int(settings, "count", 7) &&
        g_settings_get_int(settings, "count") == 7;
    g_object_unref(settings);
    g_object_unref(backend);
    return !changed;
}
"#,
        );
    let run = || p.ok(&["run", "--release"]);
    let first = run();
    assert!(
        first.contains("Generating glib-compile-schemas data"),
        "{first}"
    );
    assert!(first.contains("count 41"), "{first}");
    assert!(!run().contains("Generating"));
    p.write("data/demo.gschema.xml", &schema("org.example.demo", "42"));
    assert!(run().contains("count 42"));
    assert!(p.ok(&["test", "--release"]).contains("1 passed; 0 failed"));

    // The cache follows schemas that are added and removed.
    let has_extra = || {
        fs::read(p.dir.join(cache))
            .unwrap()
            .windows(17)
            .any(|bytes| bytes == b"org.example.extra")
    };
    p.write("data/extra.gschema.xml", &schema("org.example.extra", "1"));
    run();
    assert!(has_extra());
    p.remove("data/extra.gschema.xml");
    run();
    assert!(!has_extra());

    p.write("data/demo.gschema.xml", &schema("org.example.demo", "many"));
    let broken = p.run(&["build", "--release"]);
    assert!(!broken.status.success());
    assert!(
        text(&broken).contains("demo.gschema.xml"),
        "{}",
        text(&broken)
    );
    p.write("data/demo.gschema.xml", &schema("org.example.demo", "42"));

    // Installed programs share a cache, so it has to keep the other schemas.
    let prefix = p.dir.join("prefix");
    let installed = prefix.join("share/glib-2.0/schemas");
    let other = installed.join("other.gschema.xml");
    fs::create_dir_all(&installed).unwrap();
    fs::write(&other, schema("org.example.other", "5")).unwrap();
    // A cache left in the source tree is not part of the project.
    p.write("data/glib-2.0/schemas/gschemas.compiled", "stale");
    let program = |name: &str, directory: &Path| {
        let out = Command::new(directory.join("bin").join(name))
            .env(
                "XDG_DATA_DIRS",
                format!("{}:/usr/share", directory.join("share").display()),
            )
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    let prefix_arg = prefix.to_str().unwrap();
    p.ok(&["install", "--release", "--prefix", prefix_arg]);
    assert!(installed.join("demo.gschema.xml").is_file());
    assert!(program("show", &prefix).contains("count 42"));
    let shared = || fs::read(installed.join("gschemas.compiled")).unwrap();
    let mentions = |id: &str| {
        shared()
            .windows(id.len())
            .any(|bytes| bytes == id.as_bytes())
    };
    assert!(mentions("org.example.other"));
    p.ok(&["uninstall", "--prefix", prefix_arg]);
    assert!(mentions("org.example.other") && !mentions("org.example.demo"));
    fs::remove_file(other).unwrap();
    p.ok(&["install", "--release", "--prefix", prefix_arg]);
    p.ok(&["uninstall", "--prefix", prefix_arg]);
    assert!(!installed.join("gschemas.compiled").exists());

    // The system builds the cache when it installs a package.
    let staging = p.dir.join("staging");
    let out = Command::new(easypp())
        .args(["install", "--release", "--prefix", "/usr"])
        .current_dir(&p.dir)
        .env("DESTDIR", &staging)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let staged = staging.join("usr/share/glib-2.0/schemas");
    assert!(staged.join("demo.gschema.xml").is_file());
    assert!(!staged.join("gschemas.compiled").exists());

    if have("cmake") && have("ninja") {
        p.ok(&["export-cmake"]);
        run_cmake(
            &p,
            &[
                "-S",
                ".",
                "-B",
                "cb",
                "-G",
                "Ninja",
                "-DCMAKE_BUILD_TYPE=Release",
            ],
        );
        let build = || run_cmake(&p, &["--build", "cb"]);
        build();
        assert!(build().contains("no work to do"));
        let out = Command::new("ctest")
            .args(["--test-dir", "cb", "--output-on-failure"])
            .current_dir(&p.dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        p.write("data/demo.gschema.xml", &schema("org.example.demo", "43"));
        build();
        let prefix = p.dir.join("cmake prefix");
        run_cmake(
            &p,
            &["--install", "cb", "--prefix", prefix.to_str().unwrap()],
        );
        assert!(program("show", &prefix).contains("count 43"));
        let out = Command::new("cmake")
            .args(["--install", "cb", "--prefix", "/usr"])
            .current_dir(&p.dir)
            .env("DESTDIR", p.dir.join("cmake-staging"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        let staged = p.dir.join("cmake-staging/usr/share/glib-2.0/schemas");
        assert!(staged.join("demo.gschema.xml").is_file());
        assert!(!staged.join("gschemas.compiled").exists());
    }

    p.write(
        "data/glib-2.0/schemas/second.gschema.xml",
        &schema("org.example.second", "1"),
    );
    let split = p.run(&["build", "--release"]);
    assert!(!split.status.success());
    assert!(
        text(&split).contains("Keep all GSettings schemas"),
        "{}",
        text(&split)
    );

    p.remove("data/demo.gschema.xml");
    p.write("src/bin/show.c", "int main(void) { return 0; }\n");
    p.remove("data/glib-2.0/schemas/second.gschema.xml");
    p.ok(&["build", "--release"]);
    assert!(!p.exists(cache));
}

#[test]
fn qt_translation_catalogs_work_in_static_and_shared_libraries() {
    let Ok(bindir) = Command::new("pkg-config")
        .args(["--variable=bindir", "Qt6Core"])
        .output()
    else {
        return;
    };
    if !bindir.status.success() {
        return;
    }
    let bindir = String::from_utf8_lossy(&bindir.stdout);
    let bindir = Path::new(bindir.trim());
    if !["lconvert", "lrelease"]
        .into_iter()
        .all(|tool| bindir.join(tool).is_file() || have(tool) || have(&format!("{tool}-qt6")))
    {
        return;
    }
    let p = Project::temporary("qt-translations");
    p.write("src/libs/phrases/phrases.hpp", "int count();\n")
        .write(
            "src/libs/phrases/phrases.cpp",
            "#include \"phrases.hpp\"\nint count() { return 1; }\n",
        )
        .write(
            "src/bin/show.cpp",
            r#"#include "phrases/phrases.hpp"
#include <QtCore/QCoreApplication>
#include <cstdio>

int main(int argc, char **argv)
{
    QCoreApplication app(argc, argv);
    std::puts(qPrintable(QCoreApplication::translate("Phrases", "%n file(s)", nullptr, count())));
}
"#,
        )
        .write(
            "src/libs/phrases/i18n/en/easypp_fixture.po",
            r#"msgid ""
msgstr ""
"Content-Type: text/plain; charset=UTF-8\n"
"Plural-Forms: nplurals=2; plural=(n != 1);\n"
"X-Qt-Contexts: true\n"

#, qt-format
msgctxt "Phrases|"
msgid "%n file(s)"
msgid_plural "%n file(s)"
msgstr[0] "one file"
msgstr[1] "%n files"
"#,
        );

    let catalog = |language: &str, singular: &str, plural: &str| {
        format!(
            r#"<TS version="2.1" language="{language}">
<context><name>Phrases</name><message numerus="yes">
<source>%n file(s)</source><translation><numerusform>{singular}</numerusform><numerusform>{plural}</numerusform></translation>
</message></context></TS>"#
        )
    };
    let french = "src/libs/phrases/i18n/fr/easypp_fixture.ts";
    p.write(french, &catalog("fr", "un fichier", "%n fichiers"));
    p.write(
        "src/libs/phrases/i18n/en_US/easypp_fixture.ts",
        &catalog("en_US", "one US file", "%n US files"),
    );
    let run = |linkage: &str, language: &str| {
        let out = Command::new(easypp())
            .args(["run", "--release", "--linkage", linkage])
            .current_dir(&p.dir)
            .env("LANGUAGE", language)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    let english = run("static", "en");
    assert!(english.contains("Generating lconvert"), "{english}");
    assert!(english.lines().any(|line| line == "one file"), "{english}");
    let regional = run("static", "en-Latn-US");
    assert!(
        regional.lines().any(|line| line == "one US file"),
        "{regional}"
    );
    let localized = run("shared", "fr_CA");
    assert!(
        localized.lines().any(|line| line == "un fichier"),
        "{localized}"
    );
    let fresh = run("shared", "fr_CA");
    assert!(!fresh.contains("Generating"), "{fresh}");
    p.write(french, &catalog("fr", "un document", "%n documents"));
    let changed = run("shared", "fr_CA");
    assert!(changed.contains("Generating lrelease"), "{changed}");
    assert!(!changed.contains("Generating lconvert"), "{changed}");
    assert!(
        changed.lines().any(|line| line == "un document"),
        "{changed}"
    );

    p.write(
        "src/bin/late.cpp",
        r#"#include <QCoreApplication>
#include <QLibrary>
#include <thread>

int main(int argc, char **argv)
{
    QCoreApplication app(argc, argv);
    bool loaded = false;
    std::thread loader([&] {
        QLibrary library(QString::fromLocal8Bit(argv[1]));
        library.setLoadHints(QLibrary::PreventUnloadHint);
        loaded = library.load();
    });
    loader.join();
    QCoreApplication::processEvents();
    return !loaded || QCoreApplication::translate("Phrases", "%n file(s)", nullptr, 1)
        != QStringLiteral("un document");
}
"#,
    );
    let output = Command::new(easypp())
        .args([
            "run",
            "--release",
            "--linkage",
            "shared",
            "late",
            "--",
            "./build/shared/release/lib/phrases",
        ])
        .current_dir(&p.dir)
        .env("LANGUAGE", "fr_CA")
        .env("QT_FORCE_STDERR_LOGGING", "1")
        .output()
        .unwrap();
    let diagnostics = text(&output);
    assert!(output.status.success(), "{diagnostics}");
    assert!(
        !diagnostics.contains("Cannot create children"),
        "{diagnostics}"
    );

    if have("cmake") && have("ninja") {
        p.write(
            "src/bin/own/main.cpp",
            r#"#include <QCoreApplication>
#include <cstdio>
int main(int argc, char **argv)
{
    QCoreApplication app(argc, argv);
    std::puts(qPrintable(QCoreApplication::translate("Phrases", "%n file(s)", nullptr, 1)));
}
"#,
        )
        .write(
            "src/bin/own/i18n/fr/own.ts",
            &catalog("fr", "une pièce", "%n pièces"),
        );
        let configure = |dir| {
            run_cmake(
                &p,
                &[
                    "-S",
                    ".",
                    "-B",
                    dir,
                    "-G",
                    "Ninja",
                    "-DCMAKE_BUILD_TYPE=Release",
                ],
            )
        };
        let build = |dir| run_cmake(&p, &["--build", dir, "-j2"]);
        let run = |dir, name, args: &[&str], language| {
            let out = Command::new(p.dir.join(dir).join(name))
                .args(args)
                .current_dir(&p.dir)
                .env("LANGUAGE", language)
                .env("QT_FORCE_STDERR_LOGGING", "1")
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", text(&out));
            text(&out)
        };

        p.ok(&["export-cmake"]);
        configure("cmake-static");
        build("cmake-static");
        for (locale, expected) in [
            ("en", "one file"),
            ("en-Latn-US", "one US file"),
            ("fr_CA", "un document"),
        ] {
            assert_eq!(run("cmake-static", "show", &[], locale).trim(), expected);
        }
        assert_eq!(run("cmake-static", "own", &[], "fr").trim(), "une pièce");
        assert!(build("cmake-static").contains("no work to do"));
        p.write(french, &catalog("fr", "un dossier", "%n dossiers"));
        let changed = build("cmake-static");
        assert!(changed.contains("/fr/easypp_fixture.qm"), "{changed}");
        assert!(!changed.contains("/en/easypp_fixture.ts"), "{changed}");
        assert_eq!(
            run("cmake-static", "show", &[], "fr_CA").trim(),
            "un dossier"
        );

        // The shared library still needs to load when the consumer only uses an inline API.
        p.write(
            "src/libs/phrases/phrases.hpp",
            "inline int count() { return 1; }\n",
        );
        p.remove("src/libs/phrases/phrases.cpp");
        p.write(french, &catalog("fr", "un document", "%n documents"));
        p.ok(&["export-cmake", "--force", "--linkage", "shared"]);
        configure("cmake-shared");
        build("cmake-shared");
        assert_eq!(
            run("cmake-shared", "show", &[], "fr_CA").trim(),
            "un document"
        );
        let library = p.dir.join("cmake-shared/libphrases.so");
        let diagnostics = run(
            "cmake-shared",
            "late",
            &[library.to_str().unwrap()],
            "fr_CA",
        );
        assert!(
            !diagnostics.contains("Cannot create children"),
            "{diagnostics}"
        );

        let prefix = p.dir.join("prefix");
        run_cmake(
            &p,
            &[
                "--install",
                "cmake-shared",
                "--prefix",
                prefix.to_str().unwrap(),
            ],
        );
        let consumer = Project::temporary("installed-qt-translations");
        consumer.write(
            "main.cpp",
            &fs::read_to_string(p.dir.join("src/bin/show.cpp")).unwrap(),
        );
        consumer.write(
            "CMakeLists.txt",
            "cmake_minimum_required(VERSION 3.25)\nproject(consumer LANGUAGES CXX)\nfind_package(p CONFIG REQUIRED)\nadd_executable(consumer main.cpp)\ntarget_link_libraries(consumer PRIVATE p::phrases)\n",
        );
        run_cmake(
            &consumer,
            &[
                "-S",
                ".",
                "-B",
                "build",
                "-G",
                "Ninja",
                &format!("-DCMAKE_PREFIX_PATH={}", prefix.display()),
            ],
        );
        run_cmake(&consumer, &["--build", "build"]);
        let output = Command::new(consumer.dir.join("build/consumer"))
            .env("LANGUAGE", "fr_CA")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
        assert_eq!(text(&output).trim(), "un document");
    }
}

#[test]
fn a_kde_library_cannot_borrow_its_own_installed_headers() {
    if !have("g++") {
        return;
    }
    let project = Project::temporary("kde-self-dependency");
    project
        .write("src/libs/KF6Trial/trial.cpp", "#include <trial_export.h>\nint trial() { return 1; }\n")
        .write("sdk/include/trial_export.h", "")
        .write("sdk/lib/libKF6Trial.so.6", "")
        .write(
            "sdk/lib/cmake/KF6Trial/KF6TrialTargets.cmake",
            &format!(
                "add_library(KF6::TrialSDK SHARED IMPORTED)\nset_target_properties(KF6::TrialSDK PROPERTIES\n  INTERFACE_INCLUDE_DIRECTORIES \"{}/sdk/include\"\n  IMPORTED_LOCATION \"{}/sdk/lib/libKF6Trial.so.6\"\n)\n",
                project.dir.display(), project.dir.display(),
            ),
        );
    let output = Command::new(easypp())
        .current_dir(&project.dir)
        .env("CXX", "g++")
        .env("LIBRARY_PATH", project.dir.join("sdk/lib"))
        .args(["build", "--libs", "--release", "--linkage", "shared"])
        .output()
        .unwrap();
    let diagnostics = text(&output);
    assert!(!output.status.success(), "{diagnostics}");
    assert!(
        diagnostics.contains(
            "provider KF6::TrialSDK links an installed library with the same name as 'KF6Trial'"
        ),
        "{diagnostics}"
    );
    assert!(!diagnostics.contains("Compiling"), "{diagnostics}");

    project
        .write("src/libs/KF6Trial/trial.cpp", "int trial() { return 1; }\n")
        .write(
            "src/tests/client.cpp",
            "#include <trial_export.h>\nint main() {}\n",
        );
    let output = Command::new(easypp())
        .current_dir(&project.dir)
        .env("CXX", "g++")
        .env("LIBRARY_PATH", project.dir.join("sdk/lib"))
        .args(["test", "--release", "--linkage", "shared"])
        .output()
        .unwrap();
    let diagnostics = text(&output);
    assert!(!output.status.success(), "{diagnostics}");
    assert!(
        diagnostics.contains("client needs <trial_export.h>"),
        "{diagnostics}"
    );
    assert!(
        diagnostics.contains("Use a header from src/libs/KF6Trial"),
        "{diagnostics}"
    );

    // With no local collision, export must use the package discovered in this SDK.
    project.remove("src/libs/KF6Trial");
    let output = Command::new(easypp())
        .current_dir(&project.dir)
        .env("CXX", "g++")
        .env("LIBRARY_PATH", project.dir.join("sdk/lib"))
        .arg("export-cmake")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output));
    let cmake = fs::read_to_string(project.dir.join("CMakeLists.txt")).unwrap();
    assert!(cmake.contains("find_package(KF6Trial REQUIRED)"), "{cmake}");
}

#[test]
fn qt_source_can_include_the_moc_output_of_its_header() {
    if !have("pkg-config")
        || !Command::new("pkg-config")
            .args(["--exists", "Qt6Core"])
            .status()
            .is_ok_and(|status| status.success())
    {
        return;
    }
    let project = Project::temporary("qt-included-moc");
    project
        .write(
            "src/libs/counter/counter.hpp",
            "#pragma once\n#include <QObject>\n#ifdef __GNUC__\n#define DECLARE_COUNTER(Name) class Name : public QObject { Q_OBJECT };\nDECLARE_COUNTER(Counter)\n#endif\n",
        )
        .write(
            "src/libs/counter/counter.cpp",
            "#include \"counter.hpp\"\n#include \"moc_counter.cpp\"\n#include \"counter.moc\"\n",
        )
        .write(
            "src/libs/counter/private/clock.hpp",
            "#pragma once\n#include <QObject>\nclass Clock : public QObject { Q_OBJECT };\n",
        )
        .write(
            "src/libs/counter/clock.cpp",
            "#include \"private/clock.hpp\"\n#include \"private/moc_clock.cpp\"\n",
        )
        // The same name without anything for moc.
        .write("src/libs/counter/ticks/counter.hpp", "#pragma once\nstruct Ticks;\n")
        .write(
            "src/bin/check.cpp",
            "#include \"counter/counter.hpp\"\n#include \"counter/private/clock.hpp\"\nint main() { Counter counter; Clock clock; return !counter.inherits(\"Counter\") || !clock.inherits(\"Clock\"); }\n",
        );
    let result = project.ok(&["run", "--release", "--linkage", "shared"]);
    assert!(result.contains("Generating moc predefines"), "{result}");
    assert!(result.contains("Generating moc"), "{result}");
    assert!(
        !result
            .lines()
            .any(|line| line.contains("Compiling") && line.contains("moc_c")),
        "{result}"
    );
    let unchanged = project.ok(&["run", "--release", "--linkage", "shared"]);
    assert!(!unchanged.contains("Generating moc"), "{unchanged}");
}

#[test]
fn qt_moc_uses_the_flags_of_compile_rules() {
    if !have("pkg-config")
        || !Command::new("pkg-config")
            .args(["--exists", "Qt6Core"])
            .status()
            .is_ok_and(|status| status.success())
    {
        return;
    }
    let project = Project::temporary("qt-moc-compile-rules");
    project
        .write(
            "easypp.conf",
            "[[compile]]\npath = 'src/libs/counter'\nflags = ['-DCOUNTS=1', '-DDROPPED=1']\n",
        )
        .write(
            "src/libs/counter/easypp.conf",
            "[[compile]]\npath = '**'\nflags = ['-UDROPPED', '-include', 'src/libs/counter/config.h']\n",
        )
        .write("src/libs/counter/config.h", "#pragma once\n#define RESETS 1\n")
        .write(
            "src/libs/counter/counter.hpp",
            "#pragma once\n#include <QObject>\nclass Counter : public QObject {\n    Q_OBJECT\nQ_SIGNALS:\n#ifdef COUNTS\n    void changed();\n#endif\n#ifdef RESETS\n    void reset();\n#endif\n#ifdef DROPPED\n    void dropped();\n#endif\n};\nint signalCount();\n",
        )
        .write(
            "src/libs/counter/counter.cpp",
            "#include \"counter.hpp\"\n#ifdef COUNTS\nclass Helper : public QObject {\n    Q_OBJECT\n};\n#endif\nint signalCount() {\n    Helper helper;\n    Counter counter;\n    Q_EMIT counter.changed();\n    const auto *meta = helper.metaObject();\n    return meta->inherits(&QObject::staticMetaObject) ? Counter::staticMetaObject.methodCount() - QObject::staticMetaObject.methodCount() : -1;\n}\n#include \"counter.moc\"\n",
        )
        .write(
            "src/bin/check.cpp",
            "#include \"counter/counter.hpp\"\n#include <cstdio>\nint main() { std::printf(\"signals: %d\\n\", signalCount()); }\n",
        );
    let build = ["run", "--release", "--linkage", "shared"];
    let result = project.ok(&build);
    assert!(result.contains("signals: 2"), "{result}");
    let unchanged = project.ok(&build);
    assert!(!unchanged.contains("Generating moc"), "{unchanged}");

    // moc reads the forced header too, so a change in it reaches the signals.
    project.write("src/libs/counter/config.h", "#pragma once\n");
    let changed = project.ok(&build);
    assert!(changed.contains("signals: 1"), "{changed}");

    // Long driver options must select the same signals in moc and C++.
    project.write(
        "src/libs/counter/easypp.conf",
        "[[compile]]\npath = '**'\nflags = ['--undefine-macro=DROPPED', '--include-directory=extra', '--include=extra/force.h']\n",
    )
    .write("extra/force.h", "#include <features_for_moc.h>\n")
    .write("extra/features_for_moc.h", "#define RESETS 1\n");
    let long = project.ok(&build);
    assert!(long.contains("signals: 2"), "{long}");
    project.write("extra/features_for_moc.h", "#pragma once\n");
    let edited = project.ok(&build);
    assert!(edited.contains("signals: 1"), "{edited}");

    if have("cmake") && have("ninja") {
        project.write(
            "src/libs/counter/easypp.conf",
            "[[compile]]\npath = '**'\nflags = ['-UDROPPED']\n",
        );
        project.ok(&["export-cmake"]);
        run_cmake(
            &project,
            &[
                "-S",
                ".",
                "-B",
                "cmake-build",
                "-G",
                "Ninja",
                "-DCMAKE_BUILD_TYPE=Release",
            ],
        );
        run_cmake(&project, &["--build", "cmake-build"]);
        let output = Command::new(project.dir.join("cmake-build/check"))
            .output()
            .unwrap();
        assert!(text(&output).contains("signals: 1"), "{}", text(&output));
    }
}

#[test]
fn qt_moc_uses_the_compilers_implicit_header_paths() {
    if !have("pkg-config")
        || !Command::new("pkg-config")
            .args(["--exists", "Qt6Core"])
            .status()
            .is_ok_and(|status| status.success())
    {
        return;
    }
    let project = Project::temporary("qt-implicit-moc-headers");
    project
        .write("sdk/feature.h", "#define HAS_FEATURE 1\n")
        .write(
            "src/libs/counter/counter.hpp",
            "#pragma once\n#include <QObject>\n#include <feature.h>\nclass Counter : public QObject {\n    Q_OBJECT\n#if HAS_FEATURE\nQ_SIGNALS:\n    void changed();\n#endif\n};\n",
        )
        .write(
            "src/libs/counter/counter.cpp",
            "#include \"counter.hpp\"\n#include \"moc_counter.cpp\"\n",
        )
        .write(
            "src/bin/check.cpp",
            "#include <counter/counter.hpp>\nint main() { Counter counter; counter.changed(); }\n",
        );
    let output = Command::new(easypp())
        .current_dir(&project.dir)
        .env("CPLUS_INCLUDE_PATH", project.dir.join("sdk"))
        .args(["run", "--release", "--linkage", "shared"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output));
}

#[test]
fn qt_tests_run_headless_and_report_qt_warnings() {
    if !have("pkg-config")
        || !Command::new("pkg-config")
            .args(["--exists", "Qt6Test", "Qt6Widgets"])
            .status()
            .is_ok_and(|status| status.success())
    {
        return;
    }
    let project = Project::temporary("qt-test");
    project.write(
        "src/tests/line_edit_test.cpp",
        "#include <QTest>\n#include <QLineEdit>\n\nclass LineEditTest : public QObject {\n    Q_OBJECT\nprivate slots:\n    void types()\n    {\n        QLineEdit edit;\n        QTest::keyClicks(&edit, \"hello\");\n        QCOMPARE(edit.text(), QStringLiteral(\"hello\"));\n    }\n};\n\nQTEST_MAIN(LineEditTest)\n#include \"line_edit_test.moc\"\n",
    );
    let test = |platform: Option<&str>| {
        let mut command = Command::new(easypp());
        command
            .args(["test", "--release"])
            .current_dir(&project.dir)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("QT_FORCE_STDERR_LOGGING");
        match platform {
            Some(platform) => command.env("QT_QPA_PLATFORM", platform),
            None => command.env_remove("QT_QPA_PLATFORM"),
        };
        command.output().unwrap()
    };
    let headless = test(None);
    assert!(headless.status.success(), "{}", text(&headless));
    assert!(text(&headless).contains("1 passed"), "{}", text(&headless));

    // The user's platform wins, and Qt's reason for failing reaches the report.
    let missing = test(Some("easypp-missing-platform"));
    assert!(!missing.status.success(), "{}", text(&missing));
    assert!(
        text(&missing).contains("easypp-missing-platform"),
        "{}",
        text(&missing)
    );
}

#[test]
#[ignore = "requires Qt 6 D-Bus development tools"]
fn qt_dbus_generates_proxy_and_typed_adaptor_from_the_same_xml() {
    let project = Project::temporary("qt-dbus");
    let schema = "src/bin/echo/dbus/Receiver/echo.xml";
    let types_header = "src/bin/echo/dbus/types.h";
    let types = "#pragma once\n#include <QList>\n#include <QStringList>\nusing EchoText = QList<QStringList>;\n";
    let xml = r#"<node><interface name="org.example.Echo">
    <method name="Echo"><arg type="aas" name="message" direction="in"/>
    <annotation name="org.qtproject.QtDBus.QtTypeName.In0" value="EchoText"/>
    <arg type="aas" name="reply" direction="out"/>
    <annotation name="org.qtproject.QtDBus.QtTypeName.Out0" value="EchoText"/></method>
    </interface></node>"#;
    project
        .write(schema, xml)
        .write(types_header, types)
        // Plugin metadata often has the name of the class too.
        .write("src/bin/echo/receiver.json", "{}\n")
        .write(
            "src/bin/echo/receiver.h",
            "#pragma once\n#include <QObject>\n#include <QStringList>\nclass Receiver : public QObject {\npublic:\n    QList<QStringList> Echo(const QList<QStringList> &message) { return message; }\n};\n",
        )
        .write(
            "src/bin/echo/main.cpp",
            r#"#include "dbus/echo_adaptor.h"
#include "dbus/echo_proxy.h"
#include <QCoreApplication>
int main(int argc, char **argv) {
    QCoreApplication app(argc, argv);
    Receiver receiver;
    EchoAdaptor adaptor(&receiver);
    const EchoText message{{QStringLiteral("hello")}};
    return adaptor.Echo(message) != message
        || QByteArray(org::example::Echo::staticInterfaceName()) != "org.example.Echo";
}
"#,
        );

    let build = || project.ok(&["run", "--release", "-j4"]);
    assert_eq!(build().matches("Generating qdbusxml2cpp").count(), 2);
    assert!(!build().contains("Generating qdbusxml2cpp"));
    project.write(
        types_header,
        &format!("{types}// Updated type declarations.\n"),
    );
    assert_eq!(build().matches("Generating qdbusxml2cpp").count(), 2);
    project.write(
        schema,
        &xml.replace("</interface>", "<signal name=\"Changed\"/></interface>"),
    );
    assert_eq!(build().matches("Generating qdbusxml2cpp").count(), 2);
    project.remove("build/release/gen/bin/echo/dbus/echo_proxy.h");
    assert_eq!(build().matches("Generating qdbusxml2cpp").count(), 1);

    if have("cmake") && have("ninja") {
        project.ok(&["export-cmake"]);
        run_cmake(
            &project,
            &[
                "-S",
                ".",
                "-B",
                "build-cmake",
                "-G",
                "Ninja",
                "-DCMAKE_BUILD_TYPE=Release",
            ],
        );
        let build = || run_cmake(&project, &["--build", "build-cmake", "-j2"]);
        let generated = "build-cmake/src/bin/echo/easypp-qt-dbus/echo/dbus";
        build();
        let output = Command::new(project.dir.join("build-cmake/echo"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
        assert!(!build().contains("Generating"));
        // Request only the generated files. The final build compiles them.
        let generate = || {
            let sources = ["echo_proxy.cpp", "echo_adaptor.cpp"]
                .map(|file| format!("src/bin/echo/easypp-qt-dbus/echo/dbus/{file}"));
            run_cmake(
                &project,
                &[
                    "--build",
                    "build-cmake",
                    "--target",
                    &sources[0],
                    &sources[1],
                ],
            )
        };
        for (path, body) in [
            (types_header, format!("{types}// Updated again.\n")),
            (schema, xml.to_owned()),
        ] {
            project.write(path, &body);
            let output = generate();
            assert!(
                output.contains("Generating easypp-qt-dbus/echo/dbus/echo_proxy.cpp"),
                "{output}"
            );
            assert!(
                output.contains("Generating easypp-qt-dbus/echo/dbus/echo_adaptor.cpp"),
                "{output}"
            );
        }
        project.remove(&format!("{generated}/echo_proxy.h"));
        let output = build();
        assert!(
            output.contains("Generating easypp-qt-dbus/echo/dbus/echo_proxy.cpp"),
            "{output}"
        );
        assert!(
            !output.contains("Generating easypp-qt-dbus/echo/dbus/echo_adaptor.cpp"),
            "{output}"
        );
        let output = Command::new(project.dir.join("build-cmake/echo"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output));
    }
}

fn run_cmake(project: &Project, args: &[&str]) -> String {
    let output = Command::new("cmake")
        .args(args)
        .current_dir(&project.dir)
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

#[test]
#[ignore = "requires Qt 6 Wayland and Wayland development tools"]
fn qt_wayland_generates_and_reuses_client_bindings() {
    let project = Project::temporary("qt-wayland");
    let protocols = Project::temporary("wayland protocol package");
    let installed = "share/example-wayland-protocols/nested/easypp-example.xml";
    let dependency = "share/example-wayland-protocols/nested/example-objects.xml";
    let local = "src/bin/wayland/protocols/easypp-example.xml";
    let xml = r#"<protocol name="easypp_example">
    <interface name="easypp_ping" version="1">
        <request name="destroy" type="destructor"/>
        <request name="attach"><arg name="object" type="object" interface="easypp_parent"/></request>
    </interface>
</protocol>"#;
    let objects = r#"<protocol name="example_objects"><interface name="easypp_parent" version="1">
                <request name="destroy" type="destructor"/>
            </interface></protocol>"#;
    protocols.write(dependency, objects).write(installed, xml);
    project.write(
        "src/bin/wayland/main.cpp",
        r#"#include <qwayland-easypp-example.h>
#include <cstring>
int main() {
    return std::strcmp(QtWayland::easypp_ping::interface()->name, "easypp_ping");
}
"#,
    );
    let easypp = |args: &[&str]| {
        let out = Command::new(easypp())
            .args(args)
            .env("XDG_DATA_DIRS", protocols.dir.join("share"))
            .current_dir(&project.dir)
            .output()
            .unwrap();
        let log = text(&out);
        assert!(out.status.success(), "{log}");
        log
    };
    let run = || easypp(&["run", "--release", "-j4"]);

    let first = run();
    assert_eq!(first.matches("Generating wayland-scanner").count(), 4);
    assert_eq!(first.matches("Generating qtwaylandscanner").count(), 2);
    assert!(!run().contains("Generating"));

    if have("cmake") && have("ninja") {
        easypp(&["export-cmake"]);
        let relocated = Project::temporary("relocated wayland protocols");
        relocated.write(dependency, objects).write(installed, xml);
        let out = Command::new("cmake")
            .args([
                "-S",
                ".",
                "-B",
                "build-cmake",
                "-G",
                "Ninja",
                "-DCMAKE_BUILD_TYPE=Release",
            ])
            .current_dir(&project.dir)
            .env("CC", "clang")
            .env("CXX", "clang++")
            .env("XDG_DATA_DIRS", relocated.dir.join("share"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        let build = || run_cmake(&project, &["--build", "build-cmake", "-j4"]);
        build();
        let out = Command::new(project.dir.join("build-cmake/wayland"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        assert!(!build().contains("Generating"));
        relocated.write(
            dependency,
            &objects.replace("version=\"1\"", "version=\"2\""),
        );
        let changed = build();
        assert!(changed.contains("Generating easypp-qt-wayland/wayland/wayland-protocols/wayland-example-objects-protocol.c"), "{changed}");
        assert!(
            !changed.contains("Generating easypp-qt-wayland/wayland/qwayland-"),
            "{changed}"
        );
        let generated =
            "build-cmake/src/bin/wayland/easypp-qt-wayland/wayland/qwayland-easypp-example.h";
        project.remove(generated);
        let recovered = build();
        assert!(
            recovered.contains("Generating easypp-qt-wayland/wayland/qwayland-easypp-example.h"),
            "{recovered}"
        );
        assert!(project.exists(generated));
    }

    project.write(local, &xml.replace("version=\"1\"", "version=\"2\""));
    let changed = run();
    assert_eq!(changed.matches("Generating").count(), 4);
    assert!(changed.contains(local), "{changed}");
    project.remove("build/release/gen/bin/wayland/qwayland-easypp-example.h");
    assert_eq!(run().matches("Generating qtwaylandscanner").count(), 1);
}

#[test]
fn wayland_errors_name_the_header_and_the_protocol() {
    let project = Project::temporary("wayland-errors");
    let xml = "src/bin/demo/easypp-example.xml";
    let error = |expected: &str| {
        let out = Command::new(easypp())
            .args(["build", "--release"])
            .env("XDG_DATA_DIRS", project.dir.join("no protocols"))
            .current_dir(&project.dir)
            .output()
            .unwrap();
        let log = text(&out);
        assert!(!out.status.success() && log.contains(expected), "{log}");
    };
    project.write(
        "src/bin/demo/main.cpp",
        "#include <qwayland-easypp-example.h>\nint main() {}\n",
    );
    error("<qwayland-easypp-example.h> needs easypp-example.xml");

    project.write(xml, "<protocol name=\"other\"/>\n");
    error("declares protocol 'other', expected 'easypp-example' for <qwayland-easypp-example.h>");

    project.write(xml, "<protocol/>\n");
    error("easypp-example.xml is missing a Wayland protocol name");

    project.write(
        xml,
        r#"<protocol name="easypp_example"><interface name="easypp_ping" version="1">
    <request name="attach"><arg name="object" type="object" interface="easypp_parent"/></request>
</interface></protocol>
"#,
    );
    error("Wayland interface 'easypp_parent' is referenced but no protocol XML defines it");

    project.write("src/bin/demo/old/easypp-example.xml", "<protocol/>\n");
    error("multiple project XML files match <qwayland-easypp-example.h>");
}

#[test]
fn qt_forms_find_the_headers_of_their_widgets() {
    if !have("pkg-config")
        || !Command::new("pkg-config")
            .args(["--exists", "Qt6OpenGLWidgets"])
            .status()
            .is_ok_and(|status| status.success())
    {
        return;
    }
    let widget = |name: &str| {
        format!(
            "#pragma once\n#include <QWidget>\nclass {name} : public QWidget {{\n    Q_OBJECT\npublic:\n    using QWidget::QWidget;\n}};\n"
        )
    };
    let project = Project::temporary("qt-form-widgets");
    let form = "src/bin/app/forms/form.ui";
    let text = r#"<ui version="4.0">
 <class>Form</class>
 <widget class="QWidget" name="Form">
  <widget class="Knob" name="knob"/>
  <widget class="Lamp" name="lamp"/>
  <widget class="Dial" name="dial"/>
  <widget class="QOpenGLWidget" name="view"/>
 </widget>
 <customwidgets>
  <customwidget><class>Knob</class><extends>QWidget</extends><header>string.h</header></customwidget>
  <customwidget><class>Lamp</class><extends>QWidget</extends><header>parts/lamp.h</header></customwidget>
  <customwidget><class>Dial</class><extends>QWidget</extends><header>dial/dial.h</header></customwidget>
 </customwidgets>
</ui>
"#;
    project
        .write(form, text)
        // Only the form may find this one: <string.h> stays the system header.
        .write("src/bin/app/forms/string.h", &widget("Knob"))
        .write("src/bin/app/forms/parts/lamp.h", &widget("Lamp"))
        .write("src/libs/dial/dial.h", &widget("Dial"))
        .write("src/libs/dial/dial.cpp", "#include \"dial.h\"\n")
        .write(
            "src/bin/app/main.cpp",
            "#include \"ui_form.h\"\n#include <QApplication>\n#include <string.h>\nint main(int argc, char **argv) {\n    QApplication app(argc, argv);\n    QWidget window;\n    Ui::Form form;\n    form.setupUi(&window);\n    return strlen(form.dial->metaObject()->className()) != 4 || !form.view || !form.knob || !form.lamp;\n}\n",
        );
    project.ok(&["build"]);
    let app = |path: &str| {
        let status = Command::new(project.dir.join(path))
            .env("QT_QPA_PLATFORM", "offscreen")
            .status();
        assert!(status.unwrap().success(), "{path}");
    };
    app("build/debug/bin/app");
    let unchanged = project.ok(&["build"]);
    assert!(!unchanged.contains("Compiling"), "{unchanged}");

    if have("cmake") && have("ninja") {
        project.ok(&["export-cmake"]);
        run_cmake(&project, &["-S", ".", "-B", "build-cmake", "-G", "Ninja"]);
        run_cmake(&project, &["--build", "build-cmake"]);
        app("build-cmake/app");
    }

    project.write(form, &text.replace("dial/dial.h", "dial.h"));
    let missing = project.fails(&["build"]);
    assert!(
        missing.contains("form.ui needs \"dial.h\", which is in library 'dial'"),
        "{missing}"
    );

    project.write(form, &text.replace("parts/lamp.h", "lamp.h"));
    let missing = project.fails(&["build"]);
    assert!(
        missing.contains("'lamp.h' is at src/bin/app/forms/parts/lamp.h; write its path relative"),
        "{missing}"
    );
    // uic guesses <gauge.h> for a widget whose header the form does not name.
    let gauge = "#pragma once\n#include <QWidget>\nstruct Gauge : QWidget {\n    using QWidget::QWidget;\n};\n";
    let include = project.dir.join("sdk/include");
    project
        .write("sdk/include/gauge.h", gauge)
        .write(
            "sdk/pc/gauge.pc",
            &format!(
                "Name: gauge\nDescription: gauge\nVersion: 1\nCflags: -I{}\n",
                include.display()
            ),
        )
        .write(form, &text.replace("QOpenGLWidget", "Gauge"));
    let output = Command::new(easypp())
        .arg("build")
        .current_dir(&project.dir)
        .env("PKG_CONFIG_PATH", project.dir.join("sdk/pc"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", self::text(&output));

    project
        .write("src/libs/dial/parts/hand.h", &widget("Hand"))
        .write(form, &text.replace("parts/lamp.h", "hand.h"));
    let missing = project.fails(&["build"]);
    assert!(
        missing.contains("write its path below src/libs: \"dial/parts/hand.h\""),
        "{missing}"
    );
}

#[test]
fn qt_widget_test_header_links_the_widgets_module() {
    if !have("pkg-config")
        || !Command::new("pkg-config")
            .args(["--exists", "Qt6Widgets", "Qt6Test"])
            .status()
            .is_ok_and(|status| status.success())
    {
        return;
    }
    let project = Project::temporary("qt-test-widgets");
    project.write(
        "src/tests/check.cpp",
        "#include <QtTestWidgets>\nclass Check : public QObject {\n    Q_OBJECT\nprivate slots:\n    void widgets() { QVERIFY(qApp->inherits(\"QApplication\")); }\n};\nQTEST_MAIN(Check)\n#include \"check.moc\"\n",
    );
    let output = Command::new(easypp())
        .arg("test")
        .current_dir(&project.dir)
        .env("QT_QPA_PLATFORM", "offscreen")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output));
}

#[test]
#[ignore = "requires Qt 6 base development tools"]
fn qt_designer_form_with_multiline_root_builds() {
    let example = example_path("desktop/qt/qt-tasks");
    let p = Project::copy_example(&example);
    let form = "src/libs/window/mainwindow.ui";
    let text = fs::read_to_string(p.dir.join(form)).unwrap();
    p.write(form, &text.replace("<ui version", "<ui\n version"));
    p.ok(&["build", "-j4"]);
    assert!(p.exists("build/debug/bin/tasks"));
}

#[test]
#[ignore = "requires Qt 6 declarative development tools and Qt Quick runtime modules"]
fn qt_qml_resources_build_and_regenerate() {
    let p = Project::new("qt-qml");
    p.remove("src");
    let example = example_path("desktop/qt/qt-qml/src");
    assert!(
        Command::new("cp")
            .arg("-R")
            .arg(example)
            .arg(&p.dir)
            .status()
            .unwrap()
            .success()
    );
    let source = "src/bin/qml-counter/main.cpp";
    let main = fs::read_to_string(p.dir.join(source)).unwrap();
    let checks = r#"    if (!QFile::exists(label_resource) || !QFile::exists(":/custom/Legacy.qml")
        || QFile::exists(":/Legacy.qml")) {
        return 1;
    }
    QQmlApplicationEngine engine;"#;
    let main = main.replace("    QQmlApplicationEngine engine;", checks);
    p.write(
        source,
        &format!("#include <QtCore/QFile>\n#include \"labels/labels.hpp\"\n{main}"),
    );
    p.write(
        "src/libs/labels/labels.hpp",
        "#pragma once\ninline constexpr auto label_resource = \":/libs/labels/Label.qml\";\n",
    );
    p.write("src/libs/labels/Label.qml", "import QtQuick\nText {}\n");
    p.write(
        "src/bin/qml-counter/Legacy.qml",
        "import QtQuick\nItem {}\n",
    );
    p.write(
        "src/bin/qml-counter/custom.qrc",
        r#"<RCC><qresource prefix="/custom">
            <!-- <file>qml/Main.qml</file> -->
            <file><![CDATA[Legacy.qml]]></file>
        </qresource></RCC>"#,
    );

    let run = |command: &Path, args: &[&str]| {
        let out = Command::new(command)
            .args(args)
            .current_dir(&p.dir)
            .env("QT_QPA_PLATFORM", "offscreen")
            .env("CC", "clang")
            .env("CXX", "clang++")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{command:?} {args:?}:\n{}",
            text(&out)
        );
        text(&out)
    };
    let build_and_run = || run(Path::new(easypp()), &["run", "--release", "--", "--check"]);
    assert!(build_and_run().contains("rcc (QML)"));
    let unchanged = build_and_run();
    assert!(!unchanged.contains("rcc (QML)"));
    assert!(!unchanged.contains("Generating rcc"), "{unchanged}");
    p.write(
        "src/bin/qml-counter/qml/labels.js",
        "function counterText(count) { return ['Count:', count].join(' ') }\n",
    );
    assert!(build_and_run().contains("rcc (QML)"));
    assert!(!build_and_run().contains("rcc (QML)"));

    if have("cmake") && have("ninja") {
        p.ok(&["export-cmake"]);
        run(
            Path::new("cmake"),
            &[
                "-S",
                ".",
                "-B",
                "build-cmake",
                "-G",
                "Ninja",
                "-DCMAKE_BUILD_TYPE=Release",
            ],
        );
        run(Path::new("cmake"), &["--build", "build-cmake"]);
        run(Path::new("./build-cmake/qml-counter"), &["--check"]);
    }
}

#[test]
#[ignore = "requires Qt 6 declarative development tools"]
fn qt_qml_named_library_registers_cpp_types_under_both_linkages() {
    let project = Project::temporary("qt-qml-library");
    project
        .write(
            "src/libs/counter/qml/qmldir",
            "module Easypp.Library\nexport 2.0\ntypeinfo easypp.qmltypes\nCounterView 2.0 CounterView.qml\n",
        )
        .write(
            "src/libs/counter/qml/CounterView.qml",
            "import QtQml\nQtObject { property int value: 8 }\n",
        )
        .write(
            "src/libs/counter/counter.h",
            r#"#pragma once
#include <QObject>
#include <QtQml/qqmlregistration.h>

class Counter : public QObject {
    Q_OBJECT
    QML_ELEMENT
    Q_PROPERTY(int value READ value CONSTANT)
public:
    int value() const { return 7; }
};
"#,
        )
        .write(
            "src/bin/check.cpp",
            r#"#include <counter/counter.h>
#include <QCoreApplication>
#include <QFile>
#include <QQmlComponent>
#include <QQmlEngine>
#include <QVariant>
#include <memory>

int main(int argc, char **argv) {
    QCoreApplication app(argc, argv);
    QQmlEngine engine;
    QQmlComponent component(&engine);
    component.setData("import Easypp.Library 2.0\nCounter {}", QUrl());
    std::unique_ptr<QObject> object(component.create());
    QQmlComponent view(&engine);
    view.setData("import Easypp.Library 2.0\nCounterView {}", QUrl());
    std::unique_ptr<QObject> qmlObject(view.create());
    return !object || object->property("value").toInt() != 7
        || !qmlObject || qmlObject->property("value").toInt() != 8
        || !QFile::exists(":/qt/qml/Easypp/Library/qmldir")
        || !QFile::exists(":/qt/qml/Easypp/Library/easypp.qmltypes");
}
"#,
        );
    for linkage in ["static", "shared"] {
        let run = || project.ok(&["run", "--release", "--linkage", linkage, "-j4"]);
        assert!(run().contains("Generating qmltyperegistrar"));
        assert!(!run().contains("Generating"));

        if have("cmake") && have("ninja") {
            project.ok(&["export-cmake", "--force", "--linkage", linkage]);
            let build = format!("cmake-{linkage}");
            run_cmake(
                &project,
                &[
                    "-S",
                    ".",
                    "-B",
                    &build,
                    "-G",
                    "Ninja",
                    "-DCMAKE_BUILD_TYPE=Release",
                ],
            );
            run_cmake(&project, &["--build", &build, "-j4"]);
            let output = Command::new(project.dir.join(&build).join("check"))
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", text(&output));
            assert!(run_cmake(&project, &["--build", &build]).contains("no work to do"));

            let prefix = project.dir.join(format!("prefix-{linkage}"));
            run_cmake(
                &project,
                &["--install", &build, "--prefix", prefix.to_str().unwrap()],
            );
            check_installed_resources(&project, &prefix);
        }
    }
}

#[test]
#[ignore = "requires Qt 6 declarative development tools, CMake and Ninja"]
fn shared_qt_resources_survive_installation() {
    let project = Project::temporary("qt-shared-resources");
    project
        .write(
            "src/libs/assets/assets.h",
            "inline constexpr auto asset = \":/data/value.txt\";\n",
        )
        .write("src/libs/assets/value.txt", "hello")
        .write("src/libs/assets/Label.qml", "import QtQml\nQtObject {}\n")
        .write(
            "src/libs/assets/data.qrc",
            r#"<RCC><qresource prefix="/data"><file>value.txt</file></qresource></RCC>"#,
        )
        .write("src/libs/counter/counter.h", "#include <assets/assets.h>\n")
        .write("src/libs/counter/View.qml", "import QtQml\nQtObject {}\n")
        .write(
            "src/bin/check.cpp",
            r#"#include <counter/counter.h>
#include <QFile>
int main() {
    return !QFile::exists(asset) || !QFile::exists(":/libs/assets/Label.qml")
        || !QFile::exists(":/libs/counter/View.qml");
}
"#,
        );
    check_shared_resources(&project);
}

#[test]
#[ignore = "requires GLib development tools, CMake and Ninja"]
fn shared_glib_resources_survive_installation() {
    let project = Project::temporary("glib-shared-resources");
    project
        .write("src/libs/counter/counter.h", "#define ASSET \"/demo/value.txt\"\n")
        .write("src/libs/counter/value.txt", "hello")
        .write(
            "src/libs/counter/data.gresource.xml",
            r#"<gresources><gresource prefix="/demo"><file>value.txt</file></gresource></gresources>"#,
        )
        .write(
            "src/bin/check.cpp",
            r#"#include <counter/counter.h>
#include <gio/gio.h>
int main() {
    return !g_resources_get_info(ASSET, G_RESOURCE_LOOKUP_FLAGS_NONE, nullptr, nullptr, nullptr);
}
"#,
        );
    project.ok(&["run", "--release", "--linkage", "static"]);
    check_shared_resources(&project);
}

#[test]
#[ignore = "requires Qt 6 base development tools, CMake and Ninja"]
fn generated_library_sources_determine_static_link_dependencies() {
    let project = Project::temporary("generated-library");
    project
        // The vendor example has a main and includes its own moc output.
        // Neither one contributes a separate object to the vendor library.
        .write("src/thirdparty/demo/example.cpp", "#include <QObject>\n#include \"example.moc\"\nint main() { return 0; }\n")
        .write("src/libs/model/model.h", "#include <QObject>\nclass Model : public QObject {\n    Q_OBJECT\n};\n")
        .write("src/libs/forms/form.ui", r#"<ui version="4.0"><class>Form</class><widget class="QWidget" name="Form"/></ui>"#)
        .write("src/libs/api/api.h", "bool check();\n")
        .write("src/libs/api/api.cpp", "#include \"api.h\"\n#include <model/model.h>\nbool check() { return Model::staticMetaObject.className()[0] == 'M'; }\n")
        .write("src/bin/check.cpp", "#include <api/api.h>\nint main() { return !check(); }\n");
    let prefix = project.dir.join("prefix");
    project.ok(&["install", "--release", "--prefix", prefix.to_str().unwrap()]);
    check_pc_client(&project, &prefix, "api");
    let info = project.ok(&["info"]);
    assert!(
        info.lines()
            .any(|line| line.trim_start().starts_with("model ") && line.contains("generated")),
        "{info}"
    );
    project.ok(&["export-cmake"]);
    for (dir, name) in [("libs", "forms"), ("thirdparty", "demo")] {
        let path = format!("src/{dir}/{name}/CMakeLists.txt");
        let cmake = fs::read_to_string(project.dir.join(path)).unwrap();
        assert!(
            cmake.contains(&format!("add_library({name} INTERFACE)")),
            "{cmake}"
        );
    }
}

fn check_shared_resources(project: &Project) {
    let native = project.dir.join("native");
    project.ok(&["run", "--release", "--linkage", "shared"]);
    project.ok(&[
        "install",
        "--release",
        "--linkage",
        "shared",
        "--prefix",
        native.to_str().unwrap(),
    ]);
    check_installed_resources(project, &native);

    let exported = project.dir.join("exported");
    project.ok(&["export-cmake", "--linkage", "shared"]);
    run_cmake(
        project,
        &[
            "-S",
            ".",
            "-B",
            "out",
            "-G",
            "Ninja",
            "-DCMAKE_BUILD_TYPE=Release",
        ],
    );
    run_cmake(project, &["--build", "out", "-j4"]);
    run_cmake(
        project,
        &["--install", "out", "--prefix", exported.to_str().unwrap()],
    );
    assert!(
        Command::new(exported.join("bin/check"))
            .status()
            .unwrap()
            .success()
    );
    check_installed_resources(project, &exported);
}

fn check_installed_resources(project: &Project, prefix: &Path) {
    let consumer = Project::temporary("installed-resource-library");
    consumer.write(
        "main.cpp",
        &fs::read_to_string(project.dir.join("src/bin/check.cpp")).unwrap(),
    );
    consumer.write(
        "CMakeLists.txt",
        "cmake_minimum_required(VERSION 3.25)\nproject(consumer LANGUAGES CXX)\nfind_package(p CONFIG REQUIRED)\nadd_executable(consumer main.cpp)\ntarget_link_libraries(consumer PRIVATE p::counter)\n",
    );
    run_cmake(
        &consumer,
        &[
            "-S",
            ".",
            "-B",
            "build",
            "-G",
            "Ninja",
            &format!("-DCMAKE_PREFIX_PATH={}", prefix.display()),
            "-DCMAKE_EXE_LINKER_FLAGS=-Wl,--as-needed",
        ],
    );
    run_cmake(&consumer, &["--build", "build", "-j2"]);
    let output = Command::new(consumer.dir.join("build/consumer"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output));

    check_pc_client(project, prefix, "counter");
}

fn check_pc_client(project: &Project, prefix: &Path, library: &str) {
    let pkg_path = std::env::var_os("PKG_CONFIG_PATH");
    let pkg_path = std::env::join_paths(
        std::iter::once(prefix.join("lib/pkgconfig"))
            .chain(pkg_path.iter().flat_map(std::env::split_paths)),
    )
    .unwrap();
    let flags = Command::new("pkg-config")
        .args(["--cflags", "--libs", library])
        .env("PKG_CONFIG_PATH", pkg_path)
        .output()
        .unwrap();
    assert!(flags.status.success(), "{}", text(&flags));
    let flags = String::from_utf8(flags.stdout).unwrap();
    let output = Command::new("clang++")
        .args([
            "-std=c++23",
            "src/bin/check.cpp",
            "-Wl,--as-needed",
            "-o",
            "consumer-pc",
        ])
        .args(flags.split_whitespace())
        .arg(format!("-Wl,-rpath,{}", prefix.join("lib").display()))
        .current_dir(&project.dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output));
    let output = Command::new(project.dir.join("consumer-pc"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output));
}

#[test]
#[ignore = "requires Qt 6 declarative development tools and Qt metatype files"]
fn qt_qml_foreign_library_types_track_changes_in_the_provider() {
    let project = Project::temporary("qt-qml-foreign");
    let provider = "src/libs/models/model.h";
    let header = r#"#pragma once
#include <QSortFilterProxyModel>

class Model : public QSortFilterProxyModel {
    Q_OBJECT
    Q_PROPERTY(int modelCount READ modelCount CONSTANT)
public:
    int modelCount() const { return 7; }
};
"#;
    project
        .write(provider, header)
        .write(
            "src/libs/adapter/adapter.h",
            r#"#pragma once
#include <models/model.h>
#include <QtQml/qqmlregistration.h>

struct ModelForeign {
    Q_GADGET
    QML_FOREIGN(Model)
    QML_NAMED_ELEMENT(Model)
};
"#,
        )
        .write("src/libs/adapter/qml/qmldir", "module Easypp.Foreign\n");

    let typeinfo = project
        .dir
        .join("build/shared/release/gen/libs/adapter/easypp.qmltypes");
    let build = || project.ok(&["build", "--release", "--libs", "--linkage", "shared", "-j4"]);
    assert!(build().contains("Generating qmltyperegistrar"));
    let types = fs::read_to_string(&typeinfo).unwrap();
    assert!(types.contains("Easypp.Foreign/Model 1.0"));
    assert!(types.contains("name: \"modelCount\""));
    assert!(types.contains("name: \"QSortFilterProxyModel\""));
    assert!(!build().contains("Generating"));
    project.write(provider, &header.replace("modelCount", "modelSize"));
    assert!(build().contains("Generating qmltyperegistrar"));
    let types = fs::read_to_string(typeinfo).unwrap();
    assert!(types.contains("name: \"modelSize\""));
    assert!(!types.contains("name: \"modelCount\""));

    if have("cmake") && have("ninja") {
        project.ok(&["export-cmake", "--linkage", "shared"]);
        run_cmake(
            &project,
            &[
                "-S",
                ".",
                "-B",
                "build-cmake",
                "-G",
                "Ninja",
                "-DCMAKE_BUILD_TYPE=Release",
            ],
        );
        let build = || run_cmake(&project, &["--build", "build-cmake", "-j4"]);
        build();
        let typeinfo = project
            .dir
            .join("build-cmake/src/libs/adapter/easypp-qml/adapter/easypp.qmltypes");
        let types = fs::read_to_string(&typeinfo).unwrap();
        assert!(types.contains("Easypp.Foreign/Model 1.0"), "{types}");
        assert!(types.contains("name: \"modelSize\""), "{types}");
        assert!(types.contains("name: \"QSortFilterProxyModel\""), "{types}");
        project.write(provider, header);
        assert!(build().contains("Automatic QML type registration"));
        let types = fs::read_to_string(&typeinfo).unwrap();
        assert!(types.contains("name: \"modelCount\""), "{types}");
        assert!(!types.contains("name: \"modelSize\""), "{types}");
    }
}

#[test]
#[ignore = "requires Qt 6 Shader Tools"]
fn qt_shaders_rebuild_when_an_include_changes() {
    let project = Project::temporary("qt shaders");
    let include = "src/bin/check/shaders/colors.glsl";
    project
        .write(
            "src/bin/check/main.cpp",
            r#"#include <QCoreApplication>
#include <QFile>

int main(int argc, char **argv) {
    QCoreApplication app(argc, argv);
    QFile shader(":/shaders/effects/sample.frag.qsb");
    return !shader.open(QIODevice::ReadOnly) || shader.readAll().isEmpty();
}
"#,
        )
        .write(
            "src/bin/check/shaders/effects/sample.frag",
            r#"#version 440
#extension GL_GOOGLE_include_directive: enable
#include "../tint.glsl"

layout(location = 0) out vec4 color;

void main() { color = tint(); }
"#,
        )
        .write(
            "src/bin/check/shaders/tint.glsl",
            "#include \"colors.glsl\"\n",
        )
        .write(include, "vec4 tint() { return vec4(1, 0, 0, 1); }\n");

    let run = || project.ok(&["run", "-j4"]);
    assert!(run().contains("Generating qsb"));
    assert!(!run().contains("Generating"));
    project.write(include, "vec4 tint() { return vec4(0, 1, 0, 1); }\n");
    let output = run();
    assert!(output.contains("Generating qsb"));
    assert!(output.contains("Generating rcc (shaders)"));
    assert!(!run().contains("Generating"));

    if have("cmake") && have("ninja") {
        project.ok(&["export-cmake"]);
        run_cmake(
            &project,
            &[
                "-S",
                ".",
                "-B",
                "build-cmake",
                "-G",
                "Ninja",
                "-DCMAKE_BUILD_TYPE=Release",
            ],
        );
        let build = || run_cmake(&project, &["--build", "build-cmake", "-j2"]);
        let run = || {
            let output = Command::new(project.dir.join("build-cmake/check"))
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", text(&output));
        };
        let pack = project.dir.join(
            "build-cmake/src/bin/check/easypp-qt-shaders/check/Release/0/shaders/effects/sample.frag.qsb",
        );
        build();
        run();
        assert!(build().contains("no work to do"));
        let original = fs::read(&pack).unwrap();

        let added = "src/bin/check/shaders/new color.glsl";
        project
            .write(include, "#include \"new color.glsl\"\n")
            .write(added, "vec4 tint() { return vec4(0, 0, 1, 1); }\n");
        let output = build();
        assert!(output.contains("sample.frag.qsb"), "{output}");
        let updated = fs::read(&pack).unwrap();
        assert_ne!(original, updated);

        project.write(added, "vec4 tint() { return vec4(1, 0, 0, 1); }\n");
        let output = build();
        assert!(output.contains("sample.frag.qsb"), "{output}");
        assert_ne!(updated, fs::read(&pack).unwrap());
        run();
        assert!(build().contains("no work to do"));

        // The nested include goes through a link that qsb omits from its depfile.
        let palette = project.dir.join("src/bin/check/shaders/palette");
        project
            .write(
                "red/color.glsl",
                "vec4 tint() { return vec4(1, 0, 0, 1); }\n",
            )
            .write(
                "blue/color.glsl",
                "vec4 tint() { return vec4(0, 0, 1, 1); }\n",
            )
            .write(include, "#include \"palette/color.glsl\"\n");
        std::os::unix::fs::symlink(project.dir.join("red"), &palette).unwrap();
        build();
        let red = fs::read(&pack).unwrap();
        assert!(build().contains("no work to do"));
        fs::remove_file(&palette).unwrap();
        std::os::unix::fs::symlink(project.dir.join("blue"), &palette).unwrap();
        assert!(build().contains("sample.frag.qsb"));
        assert_ne!(red, fs::read(&pack).unwrap());
        assert!(build().contains("no work to do"));
    }
}

#[test]
#[ignore = "requires Qt 6 Shader Tools and declarative tools"]
fn qt_shaders_follow_the_build_type_and_the_qml_module() {
    let project = Project::temporary("qt shader options");
    project
        .write(
            "src/bin/check/main.cpp",
            r#"#include <QCoreApplication>
#include <QFile>

int main(int argc, char **argv) {
    QCoreApplication app(argc, argv);
    return !QFile::exists(":/qt/qml/Org/Example/shaders/a&b.vert.qsb") || !QFile::exists(":/own/note.txt");
}
"#,
        )
        .write("src/bin/check/qml/qmldir", "module Org.Example\n")
        .write("src/bin/check/qml/Item.qml", "import QtQml\nQtObject {}\n")
        .write(
            "src/bin/check/shaders/a&b.vert",
            "#version 440\nlayout(location = 0) in vec4 p;\nvoid main() { gl_Position = p; }\n",
        )
        // Its generated source has another name than that of the shaders.
        .write(
            "src/bin/check/easypp_shaders.qrc",
            "<RCC><qresource prefix=\"/own\"><file>note.txt</file></qresource></RCC>\n",
        )
        .write("src/bin/check/note.txt", "note\n");

    let command = |args: &[&str]| {
        let output = project.ok(args);
        let mut lines = output.lines();
        let line = lines.find(|line| line.contains("--glsl")).expect(&output);
        line.split(" --depfile").next().unwrap().to_owned()
    };
    let common = "--glsl 100es,120,150 --hlsl 50 --msl 12 -b";
    let debug = command(&["run", "-v"]);
    assert!(debug.ends_with(&format!("{common} -g")), "{debug}");
    let release = command(&["run", "--release", "-v"]);
    let optimize = if have("spirv-opt") { " -O" } else { "" };
    assert!(
        release.ends_with(&format!("{common}{optimize}")),
        "{release}"
    );

    project.ok(&["export-cmake"]);
    let cmake = fs::read_to_string(project.dir.join("src/bin/check/CMakeLists.txt")).unwrap();
    for expected in [
        r#""$<$<CONFIG:Debug>:-g>""#,
        r#""$<$<AND:$<NOT:$<CONFIG:Debug>>,$<BOOL:${EASYPP_SPIRV_OPT}>>:-O>""#,
    ] {
        assert!(cmake.contains(expected), "{expected} in\n{cmake}");
    }
    let root = fs::read_to_string(project.dir.join("CMakeLists.txt")).unwrap();
    assert!(root.contains("find_program(EASYPP_SPIRV_OPT spirv-opt "));
}

#[test]
#[cfg(target_os = "linux")]
fn generators_ignore_unused_files_in_other_encodings() {
    use std::os::unix::ffi::OsStrExt;
    let project = Project::temporary("generator encoding");
    project.write("src/bin/check/main.cpp", "int main() {}\n");
    let add = |folder: &[u8], name: &[u8], text: &str| {
        let base = project.dir.join("src/bin/check");
        let folder = base.join(std::ffi::OsStr::from_bytes(folder));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(std::ffi::OsStr::from_bytes(name)), text).unwrap();
    };
    for name in ["a.frag", "a.proto", "a.ts", "a.js"] {
        add(b"other/\xff", name.as_bytes(), "");
    }
    add(b"other", b"\xff.ui", "<interface/>");
    project.ok(&["build"]);
    // Qt's tools cannot open such a file, and it is not left out silently.
    add(b"shaders", b"\xff.frag", "");
    let error = project.fails(&["build"]);
    assert!(error.contains("src/bin/check/shaders/"), "{error}");
}

#[test]
#[ignore = "requires Qt 6 declarative tools, Qt Quick, and clang-tidy"]
fn qt_qml_named_module_registers_and_lints_cpp_types() {
    let p = Project::new("qt-qml-module");
    p.remove("src");
    let example = example_path("desktop/qt/qt-qml-module/src");
    assert!(
        Command::new("cp")
            .arg("-R")
            .arg(example)
            .arg(&p.dir)
            .status()
            .unwrap()
            .success()
    );
    let run = |command: &Path, args: &[&str]| {
        let out = Command::new(command)
            .args(args)
            .current_dir(&p.dir)
            .env("QT_QPA_PLATFORM", "offscreen")
            .env("CC", "clang")
            .env("CXX", "clang++")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{command:?} {args:?}:\n{}",
            text(&out)
        );
        text(&out)
    };
    let easypp = Path::new(easypp());
    let build = || run(easypp, &["run", "--release", "--", "--check"]);
    assert!(build().contains("qmltyperegistrar"));
    assert!(!build().contains("Generating"));
    let header = "src/bin/qml-counter/Counter.hpp";
    let contents = fs::read_to_string(p.dir.join(header)).unwrap();
    p.write(
        header,
        &contents.replace("QML_ELEMENT", "QML_NAMED_ELEMENT(Counter)"),
    );
    assert!(build().contains("qmltyperegistrar"));
    assert!(run(easypp, &["lint", "--release"]).contains("QML in qml-counter"));
    if have("cmake") && have("ninja") {
        p.ok(&["export-cmake"]);
        run(
            Path::new("cmake"),
            &[
                "-S",
                ".",
                "-B",
                "build-cmake",
                "-G",
                "Ninja",
                "-DCMAKE_BUILD_TYPE=Release",
            ],
        );
        run(Path::new("cmake"), &["--build", "build-cmake"]);
        run(Path::new("./build-cmake/qml-counter"), &["--check"]);
    }
    let main = "src/bin/qml-counter/qml/Main.qml";
    let contents = fs::read_to_string(p.dir.join(main)).unwrap();
    p.write(
        main,
        &contents.replace("counter.value", "counter.missingProperty"),
    );
    let diagnostics = p.fails(&["lint", "--release"]);
    assert!(
        diagnostics.contains("src/bin/qml-counter/qml/Main.qml"),
        "{diagnostics}"
    );
    assert!(diagnostics.contains("missingProperty"), "{diagnostics}");

    p.write(main, &format!("import Easypp.Fixture.Missing\n{contents}"));
    let out = Command::new(easypp)
        .args(["run", "--release", "--", "--check"])
        .current_dir(&p.dir)
        .env("QT_QPA_PLATFORM", "offscreen")
        .env_remove("QT_FORCE_STDERR_LOGGING")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let diagnostics = text(&out);
    assert!(
        diagnostics.contains("module \"Easypp.Fixture.Missing\" is not installed"),
        "{diagnostics}"
    );
    assert!(
        diagnostics.contains("QML module 'Easypp.Fixture.Missing' was unavailable at runtime"),
        "{diagnostics}"
    );
    assert!(diagnostics.contains("QML_IMPORT_PATH"), "{diagnostics}");
}

#[test]
fn kconfig_errors_name_the_configuration_and_the_schema() {
    let p = Project::temporary("kconfig-errors");
    p.write("src/bin/demo/main.cpp", "int main() {}\n")
        .write("src/bin/demo/options.kcfgc", "ClassName=Options\n");
    let fails = |expected: &str| {
        let error = p.fails(&["build"]);
        assert!(error.contains(expected), "{error}");
    };
    fails("src/bin/demo/options.kcfgc: missing File= schema");
    p.write(
        "src/bin/demo/options.kcfgc",
        "ClassName=Options\n File = schemas/options.kcfg \n",
    );
    fails(
        "src/bin/demo/options.kcfgc: KConfig schema src/bin/demo/schemas/options.kcfg does not exist",
    );
}

#[test]
fn qt_dbus_errors_name_the_xml_and_the_missing_header() {
    let p = Project::temporary("qt-dbus-errors");
    let includes = |header: &str| format!("#include \"dbus/{header}\"\nint main() {{}}\n");
    p.write("src/bin/demo/main.cpp", &includes("echo_adaptor.h"))
        .write("src/bin/demo/dbus/echo.xml", "<node/>\n");
    let fails = |expected: &str| {
        let error = p.fails(&["build"]);
        assert!(error.contains(expected), "{error}");
    };
    fails("src/bin/demo/dbus/echo.xml: put adaptor XML under dbus/<ParentClass>/");
    p.remove("src/bin/demo/dbus/echo.xml");
    p.write("src/bin/demo/dbus/Receiver/echo.xml", "<node/>\n");
    fails(
        "src/bin/demo/dbus/Receiver/echo.xml: expected one header for D-Bus adaptor parent Receiver next to the dbus directory",
    );
    p.write("src/bin/demo/main.cpp", &includes("echo_proxy.h"))
        .write("src/bin/demo/dbus/echo.xml", "<node/>\n");
    fails(
        "multiple D-Bus XML files match dbus/echo_proxy.h: src/bin/demo/dbus/Receiver/echo.xml, src/bin/demo/dbus/echo.xml",
    );
}

#[test]
fn qt_translation_errors_name_the_catalog() {
    let p = Project::temporary("qt-translation-errors");
    p.write("src/bin/demo/main.cpp", "int main() {}\n");
    let fails = |catalog: &str, expected: &str| {
        let catalog = format!("src/bin/demo/i18n/{catalog}");
        p.write(&catalog, "<TS/>\n");
        let error = p.fails(&["build"]);
        assert!(error.contains(&format!("{catalog} {expected}")), "{error}");
        p.remove(&catalog);
    };
    for misplaced in ["demo.ts", "fr/old/demo.po"] {
        fails(misplaced, "should be in i18n/<locale>/<catalog>.po or .ts");
    }
    for invalid in ["fr/a.b.ts", "f r/demo.ts"] {
        fails(invalid, "has an invalid Qt catalog or locale name");
    }
    p.write("src/bin/demo/i18n/pt-BR/demo.ts", "<TS/>\n");
    fails("pt_BR/demo.po", "duplicates Qt catalog demo for pt_BR");
}

/// Exercises real KConfig output, including its generated Q_OBJECT class,
/// transitive library headers, schema edits and recovery of either output.

#[test]
#[ignore = "requires Qt6, KDE Frameworks 6 development tools, CMake and Ninja"]
fn kde_kconfig_incremental_build() {
    let p = Project::new("kconfig");
    p.write(
        "src/libs/prefs/options.kcfgc",
        "File=options.kcfg\nClassName=Options\nSingleton=true\nGenerateProperties=true\n",
    );
    let schema = |n| {
        format!(
            r#"<?xml version="1.0"?><kcfg xmlns="http://www.kde.org/standards/kcfg/1.0"><kcfgfile name="easypp-test"/><group name="General"><entry name="Count" type="Int"><default>{n}</default></entry></group></kcfg>"#
        )
    };
    p.write("src/libs/prefs/options.kcfg", &schema(7));
    // This one has no Q_OBJECT, and the next one another header extension.
    p.write(
        "src/libs/prefs/plain.kcfgc",
        "File=options.kcfg\nClassName=Plain\n",
    );
    p.write(
        "src/libs/prefs/other.kcfgc",
        "File=options.kcfg\nClassName=Other\nGenerateProperties=true\nHeaderExtension=hpp\n",
    );
    p.write(
        "src/libs/prefs/prefs.h",
        "#pragma once\n#include \"options.h\"\nint count();\n",
    );
    p.write(
        "src/libs/prefs/prefs.cpp",
        r#"#include "prefs.h"
#include "other.hpp"
#include "plain.h"
int count() {
    const int n = Options::count();
    return Plain().count() == n && Other().count() == n ? n : -1;
}
"#,
    );
    p.write("src/bin/check.cpp", "#include <QCoreApplication>\n#include <cstdlib>\n#include \"prefs/prefs.h\"\nint main(int argc, char **argv) { QCoreApplication app(argc, argv); return count() == std::atoi(argv[1]) ? 0 : 1; }\n");
    let first = p.ok(&["run", "check", "--", "7"]);
    assert!(first.contains("kconfig"), "{first}");
    assert!(!p.ok(&["build"]).contains("Generating"));
    p.write("src/libs/prefs/options.kcfg", &schema(9));
    assert!(p.ok(&["run", "check", "--", "9"]).contains("Generating"));
    p.remove("build/debug/gen/libs/prefs/options.h");
    assert!(p.ok(&["run", "check", "--", "9"]).contains("Generating"));
    p.remove("build/debug/gen/libs/prefs/options.cpp");
    assert!(p.ok(&["run", "check", "--", "9"]).contains("Generating"));
    p.ok(&["export-cmake"]);
    run_cmake(&p, &["-S", ".", "-B", "build-cmake", "-G", "Ninja"]);
    run_cmake(&p, &["--build", "build-cmake"]);
    let exported = Command::new(p.dir.join("build-cmake/check"))
        .arg("9")
        .output()
        .unwrap();
    assert!(exported.status.success(), "{}", text(&exported));
    p.write(
        "src/libs/prefs/options.kcfgc",
        "File=missing.kcfg\nClassName=Options\n",
    );
    assert!(p.fails(&["build"]).contains("does not exist"));
}

#[test]
#[ignore = "requires GLib development tools, CMake and Ninja"]
fn glib_resources_follow_a_redirected_asset_directory() {
    use std::os::unix::fs::symlink;

    let p = Project::temporary("glib-asset-link");
    p.write("first/value.txt", "old")
        .write("second/value.txt", "new")
        .write("third/value.txt", "last")
        .write(
            "src/bin/check/data.gresource.xml",
            r#"<gresources><gresource prefix="/demo"><file alias="value.txt">linked assets/value.txt</file></gresource></gresources>"#,
        )
        .write(
            "src/bin/check/main.c",
            r#"#include <gio/gio.h>
#include <stdio.h>
int main(void) {
    GBytes *data = g_resources_lookup_data("/demo/value.txt", 0, NULL);
    if (!data) return 1;
    fwrite(g_bytes_get_data(data, NULL), 1, g_bytes_get_size(data), stdout);
    g_bytes_unref(data);
    return 0;
}
"#,
        );
    let link = p.dir.join("src/bin/check/linked assets");
    let run = || {
        let out = p.run(&["run", "--release"]);
        assert!(out.status.success(), "{}", text(&out));
        String::from_utf8(out.stdout).unwrap()
    };
    let current = p.dir.join("first/current");
    symlink("../second", &current).unwrap();
    symlink(p.dir.join("first"), &link).unwrap();
    assert_eq!(run(), "old");
    p.ok(&["export-cmake"]);
    run_cmake(
        &p,
        &[
            "-S",
            ".",
            "-B",
            "build-cmake",
            "-G",
            "Ninja",
            "-DCMAKE_BUILD_TYPE=Release",
        ],
    );
    let build = || run_cmake(&p, &["--build", "build-cmake"]);
    let exported = || {
        let out = Command::new(p.dir.join("build-cmake/check"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        String::from_utf8(out.stdout).unwrap()
    };
    build();
    assert_eq!(exported(), "old");
    assert!(build().contains("no work to do"));
    // All assets predate the first build. Only the directory links change.
    fs::remove_file(&link).unwrap();
    symlink(&current, &link).unwrap();
    assert_eq!(run(), "new");
    assert!(!p.ok(&["build", "--release"]).contains("Generating"));
    build();
    assert_eq!(exported(), "new");
    assert!(build().contains("no work to do"));
    // The dependency file now goes through a second, relative symlink.
    fs::remove_file(&current).unwrap();
    symlink("../third", &current).unwrap();
    assert_eq!(run(), "last");
    build();
    assert_eq!(exported(), "last");
    assert!(build().contains("no work to do"));
}

#[test]
#[ignore = "requires GLib development tools"]
fn glib_resources_build_and_regenerate() {
    let p = Project::new("glib-resources");
    p.remove("src/bin/hello.cpp");
    p.write("src/bin/check/app.gresource.xml",
        "<gresources><gresource prefix=\"/demo\"><file>message &amp; data.txt</file></gresource></gresources>\n");
    let resource = "src/bin/check/message & data.txt";
    p.write(resource, &"a".repeat(6_000));
    p.write(
        "src/bin/check/main.c",
        r#"
#include <gio/gio.h>
int main(void) {
    GBytes *bytes = g_resources_lookup_data("/demo/message & data.txt", 0, NULL);
    if (!bytes) return 1;
    g_bytes_unref(bytes);
    return 0;
}
"#,
    );
    assert!(p.ok(&["run", "check"]).contains("glib-compile-resources"));
    let info = p.ok(&["info"]);
    assert!(
        info.contains("GResource src/bin/check/app.gresource.xml"),
        "{info}"
    );
    assert!(!info.contains("qt: gresource"), "{info}");
    assert!(!p.ok(&["build"]).contains("Generating"));
    p.write(resource, &"b".repeat(6_000));
    assert!(p.ok(&["run", "check"]).contains("glib-compile-resources"));
    assert!(!p.ok(&["build"]).contains("Generating"));

    if have("cmake") && have("ninja") {
        p.ok(&["export-cmake"]);
        let cmake = |args: &[&str]| {
            let out = Command::new("cmake")
                .args(args)
                .current_dir(&p.dir)
                .env("CC", "clang")
                .env("CXX", "clang++")
                .output()
                .unwrap();
            assert!(out.status.success(), "cmake {args:?}:\n{}", text(&out));
            text(&out)
        };
        cmake(&["-S", ".", "-B", "build-cmake", "-G", "Ninja"]);
        assert!(cmake(&["--build", "build-cmake"]).contains("Generating"));
        assert!(!cmake(&["--build", "build-cmake"]).contains("Generating"));
        p.write(resource, &"c".repeat(6_000));
        assert!(cmake(&["--build", "build-cmake"]).contains("Generating"));
    }
}

#[test]
fn gtk_builder_finds_signal_handlers_in_the_program() {
    if !have("pkg-config") || !package("gtk4") {
        return;
    }
    let p = Project::temporary("gtk-builder");
    // GtkBuilder looks handlers up by name in the running program. An entry
    // buffer emits signals without a display.
    p.write(
        "src/bin/demo/main.c",
        r#"#include <gtk/gtk.h>
void on_inserted(GtkEntryBuffer *buffer, guint position, char *text, guint count, gpointer data);
void on_inserted(GtkEntryBuffer *buffer, guint position, char *text, guint count, gpointer data) {
    (void)buffer; (void)position; (void)count; (void)data;
    g_print("inserted %s\n", text);
}
int main(void) {
    const char *ui = "<interface><object class='GtkEntryBuffer' id='name'>"
        "<signal name='inserted-text' handler='on_inserted'/></object></interface>";
    GtkBuilder *builder = gtk_builder_new();
    GError *error = nullptr;
    if (!gtk_builder_add_from_string(builder, ui, -1, &error)) {
        g_printerr("%s\n", error->message);
        return 1;
    }
    gtk_entry_buffer_set_text(GTK_ENTRY_BUFFER(gtk_builder_get_object(builder, "name")), "Ada", -1);
    g_object_unref(builder);
}
"#,
    );
    for args in [&["run"][..], &["run", "--release"]] {
        let output = p.ok(args);
        assert!(output.contains("inserted Ada"), "{output}");
    }
    run_debug_export(&p, &["demo"]);
}

#[test]
fn glib_callback_casts_run_in_debug_builds() {
    if !have("pkg-config") || !package("glib-2.0") {
        return;
    }
    let p = Project::temporary("glib-callbacks");
    // GLib's documentation casts callbacks to generic types such as GFunc.
    // Clang's function type check would stop the program at the call.
    let source = |bump: &str| {
        format!(
            "#include <glib.h>\nstatic void bump(int *value, gpointer) {{ ++*value; }}\n\
             static void each(GFunc call, int *value) {{ call(value, nullptr); }}\n\
             int main(void) {{ int value = 0; each({bump}, &value); return value != 1; }}\n"
        )
    };
    p.write("src/bin/plain.c", &source("(GFunc)bump"))
        .write("src/bin/plus.cpp", &source("reinterpret_cast<GFunc>(bump)"));
    p.ok(&["run", "plain"]);
    p.ok(&["run", "plus"]);
    run_debug_export(&p, &["plain", "plus"]);
}

fn run_debug_export(p: &Project, programs: &[&str]) {
    if !have("cmake") || !have("ninja") {
        return;
    }
    p.ok(&["export-cmake"]);
    run_cmake(p, &["-S", ".", "-B", "build-cmake", "-G", "Ninja"]);
    run_cmake(p, &["--build", "build-cmake"]);
    for program in programs {
        let out = Command::new(p.dir.join("build-cmake").join(program))
            .output()
            .unwrap();
        assert!(out.status.success(), "{program}: {}", text(&out));
    }
}
