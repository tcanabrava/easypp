use super::support::*;

const COMMON: &str = "syntax = \"proto3\"; package weather; message Reading { int32 value = 1; }\n";
const FORECAST: &str = r#"
syntax = "proto3";
package weather;
import "shared/reading.proto";
message Forecast { Reading reading = 1; }
service ForecastService { rpc Get(Reading) returns (Forecast); }
"#;

#[test]
fn protobuf_generates_cpp_and_tracks_imports_through_install() {
    if !have("protoc") || !package("protobuf") {
        return;
    }
    let p = Project::temporary("protobuf C++");
    let schema = "src/libs/weather/proto/shared/reading.proto";
    let main = r#"
#include <weather/forecast.hpp>
int main() {
    weather::Forecast forecast;
    forecast.mutable_reading()->set_value(42);
    return forecast.reading().value() != 42;
}
"#;
    p.write(schema, COMMON)
        .write("src/libs/weather/proto/api/forecast.proto", FORECAST)
        .write(
            "src/libs/weather/forecast.hpp",
            "#include <api/forecast.pb.h>\n",
        )
        .write("src/bin/demo.cpp", main);
    let run = || p.ok(&["run", "--release", "-j2"]);
    assert!(run().contains("Generating protoc"));
    assert!(!run().contains("Generating"));

    p.write(schema, &format!("{COMMON}\n// Import changed.\n"));
    assert!(run().contains("Generating protoc src/libs/weather/proto/api/forecast.proto"));
    if !export_and_run(&p, "demo") {
        return;
    }
    p.write(schema, &format!("{COMMON}\n// Import changed again.\n"));
    assert!(cmake(&p, &["--build", "cmake-build", "-j2"]).contains("forecast.pb.cc"));
    assert!(cmake(&p, &["--build", "cmake-build"]).contains("no work to do"));

    // A final line ending must not become part of the last prerequisite.
    p.write("import.d", "out: one\\\r\n two words\r\n");
    cmake(
        &p,
        &[
            "-Doutput=out",
            "-Ddepfile=import.d",
            "-P",
            "cmake/EasyppProtobufDepfile.cmake",
        ],
    );
    assert_eq!(
        fs::read_to_string(p.dir.join("import.d")).unwrap(),
        "out: one two\\ words\n"
    );

    let native = p.dir.join("native-prefix");
    let exported = p.dir.join("cmake-prefix");
    p.ok(&["install", "--release", "--prefix", native.to_str().unwrap()]);
    cmake(
        &p,
        &[
            "--install",
            "cmake-build",
            "--prefix",
            exported.to_str().unwrap(),
        ],
    );

    let consumer = Project::temporary("protobuf-consumer");
    consumer.write("main.cpp", main).write(
        "CMakeLists.txt",
        "cmake_minimum_required(VERSION 3.25)\nproject(consumer LANGUAGES CXX)\nfind_package(p CONFIG REQUIRED)\nadd_executable(consumer main.cpp)\ntarget_link_libraries(consumer PRIVATE p::weather)\n",
    );
    for (build, prefix) in [("native", native), ("exported", exported)] {
        assert!(prefix.join("include/weather/api/forecast.pb.h").is_file());
        assert!(prefix.join("include/weather/shared/reading.pb.h").is_file());
        cmake(
            &consumer,
            &[
                "-S",
                ".",
                "-B",
                build,
                "-G",
                "Ninja",
                &format!("-DCMAKE_PREFIX_PATH={}", prefix.display()),
            ],
        );
        cmake(&consumer, &["--build", build]);
        run_binary(&consumer.dir.join(build).join("consumer"));
    }

    p.write("src/libs/weather/shared/reading.pb.h", "// handwritten\n");
    let conflict = "multiple headers would install to include/weather/shared/reading.pb.h";
    let prefix = p.dir.join("collision-prefix");
    for args in [
        &["export-cmake", "--force"][..],
        &["install", "--release", "--prefix", prefix.to_str().unwrap()],
    ] {
        let diagnostic = p.fails(args);
        assert!(diagnostic.contains(conflict), "{diagnostic}");
    }
}

#[test]
fn exported_protobuf_tracks_a_redirected_schema_directory() {
    use std::os::unix::fs::symlink;

    if !have("protoc") || !package("protobuf") || !have("cmake") || !have("ninja") {
        return;
    }
    let p = Project::temporary("protobuf-link");
    p.write("src/bin/demo/proto/shared/reading.proto", COMMON)
        .write("src/bin/demo/proto/api/forecast.proto", FORECAST)
        .write("second/reading.proto", &COMMON.replace("value = 1", "value = 2"))
        .write(
            "src/bin/demo/main.cpp",
            "#include \"api/forecast.pb.h\"\n#include <cstdio>\nint main() { std::printf(\"%d\", weather::Reading::kValueFieldNumber); }\n",
        );
    p.ok(&["export-cmake"]);
    // Both versions predate the first build of the exported project.
    let shared = p.dir.join("src/bin/demo/proto/shared");
    fs::rename(&shared, p.dir.join("first")).unwrap();
    symlink(p.dir.join("first"), &shared).unwrap();
    cmake(
        &p,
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
    let build = || cmake(&p, &["--build", "out", "-j2"]);
    let field_number = || {
        let out = Command::new(p.dir.join("out/demo")).output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
        out.stdout
    };
    build();
    assert_eq!(field_number(), b"1");
    assert!(build().contains("no work to do"));
    fs::remove_file(&shared).unwrap();
    symlink(p.dir.join("second"), &shared).unwrap();
    let output = build();
    assert!(output.contains("forecast.pb.cc"), "{output}");
    assert_eq!(field_number(), b"2");
    assert!(build().contains("no work to do"));
}

#[test]
fn protobuf_c_uses_the_c_plugin_and_runtime() {
    // The protoc plugins and gdbus-codegen reject --version. Let the
    // actual generation step report failures once the executable is present.
    if !have("protoc") || !in_path("protoc-gen-c") || !package("libprotobuf-c") {
        return;
    }
    let p = Project::temporary("protobuf-c");
    p.write("src/bin/demo/reading.proto", COMMON).write(
        "src/bin/demo/main.c",
        r#"
#include "reading.pb-c.h"
int main(void) {
    Weather__Reading message = WEATHER__READING__INIT;
    message.value = 42;
    return weather__reading__get_packed_size(&message) == 0;
}
"#,
    );
    p.write("src/bin/checked-in/reading.proto", "Ignored schema\n")
        .write(
            "src/bin/checked-in/reading.pb-c.h",
            "enum { expected = 42 };\n",
        )
        .write(
            "src/bin/checked-in/main.c",
            "#include \"reading.pb-c.h\"\nint main(void) { return expected != 42; }\n",
        );
    assert!(
        p.ok(&["run", "--release", "demo"])
            .contains("Generating protoc")
    );
    assert!(
        !p.ok(&["run", "--release", "checked-in"])
            .contains("Generating protoc")
    );
    export_and_run(&p, "demo");
}

#[test]
fn grpc_header_selects_the_cpp_service_plugin() {
    if !have("protoc") || !in_path("grpc_cpp_plugin") || !package("protobuf") || !package("grpc++")
    {
        return;
    }
    let p = Project::temporary("grpc");
    p.write("src/bin/demo/proto/shared/reading.proto", COMMON)
        .write("src/bin/demo/proto/api/forecast.proto", FORECAST)
        .write(
            "src/bin/demo/main.cpp",
            "#include \"api/forecast.grpc.pb.h\"\nint main() { weather::ForecastService::Service server; return 0; }\n",
        );
    let run = || p.ok(&["run", "--release", "-j2"]);
    run();
    assert!(!run().contains("Generating"));
    p.remove("build/release/gen/bin/demo/protobuf/api/forecast.grpc.pb.h");
    assert!(run().contains("Generating protoc src/bin/demo/proto/api/forecast.proto"));
    export_and_run(&p, "demo");
}

#[cfg(unix)]
#[test]
fn schemas_name_the_missing_protoc_plugin() {
    let p = Project::temporary("protoc-plugin");
    let bin = p.dir.join("tools");
    fs::create_dir_all(&bin).unwrap();
    for tool in ["clang", "clang++", "ar", "ld", "pkg-config"] {
        let path = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join(tool))
            .find(|path| path.is_file());
        if let Some(path) = path {
            std::os::unix::fs::symlink(path, bin.join(tool)).unwrap();
        }
    }
    // Finding the programs is enough to report the one that is missing.
    std::os::unix::fs::symlink("/bin/false", bin.join("protoc")).unwrap();
    p.write("src/bin/demo/reading.proto", COMMON);
    for (header, plugin, package) in [
        (
            "reading.pb-c.h",
            "protoc-gen-c",
            "the protobuf-c compiler plugin",
        ),
        (
            "reading.grpc.pb.h",
            "grpc_cpp_plugin",
            "the gRPC C++ compiler plugin",
        ),
    ] {
        let source = format!("#include \"{header}\"\nint main() {{ return 0; }}\n");
        p.write("src/bin/demo/main.cpp", &source);
        let out = Command::new(easypp())
            .args(["build", "--release"])
            .env("PATH", &bin)
            .current_dir(&p.dir)
            .output()
            .unwrap();
        let log = text(&out);
        assert!(!out.status.success(), "{log}");
        assert!(log.contains(plugin) && log.contains(package), "{log}");
        assert!(log.contains("reading.proto"), "{log}");
    }
}

#[test]
fn gdbus_xml_generates_glib_bindings() {
    if !in_path("gdbus-codegen") || !package("gio-2.0") {
        return;
    }
    let p = Project::temporary("gdbus");
    let xml = "src/bin/demo/weather.gdbus.xml";
    let interface =
        "<node><interface name='org.example.Weather'><method name='Read'/></interface></node>\n";
    p.write(xml, interface).write(
        "src/bin/demo/main.c",
        "#include \"weather.gdbus.h\"\nint main(void) { return !g_dbus_interface_info_lookup_method(org_example_weather_interface_info(), \"Read\"); }\n",
    );
    let run = || p.ok(&["run", "--release"]);
    assert!(run().contains("Generating gdbus-codegen"));
    assert!(!run().contains("Generating"));
    p.remove("build/release/gen/bin/demo/gdbus/weather.gdbus.h");
    assert!(run().contains("Generating gdbus-codegen"));
    p.write(xml, &format!("{interface}\n<!-- changed -->\n"));
    assert!(run().contains("Generating gdbus-codegen"));
    export_and_run(&p, "demo");

    p.write("src/bin/demo/old/weather.gdbus.xml", interface);
    let error = p.fails(&["build", "--release"]);
    assert!(error.contains("duplicate gdbus-codegen source"), "{error}");
    p.remove("src/bin/demo/old/weather.gdbus.xml");

    // The generated code calls handlers through a generic function type, which
    // the sanitizers of a debug build must not report.
    p.write(
        "src/bin/demo/main.c",
        "#include \"weather.gdbus.h\"\nstatic gboolean on_read(OrgExampleWeather *weather, GDBusMethodInvocation *call, gpointer data) { *(int *)data = weather != nullptr && call == nullptr; return TRUE; }\nint main(void) {\n  int seen = 0; gboolean handled = FALSE;\n  OrgExampleWeather *weather = org_example_weather_skeleton_new();\n  g_signal_connect(weather, \"handle-read\", G_CALLBACK(on_read), &seen);\n  g_signal_emit_by_name(weather, \"handle-read\", nullptr, &handled);\n  g_object_unref(weather);\n  return !seen || !handled;\n}\n",
    );
    p.ok(&["run"]);
}

fn export_and_run(p: &Project, executable: &str) -> bool {
    if !have("cmake") || !have("ninja") {
        return false;
    }
    p.ok(&["export-cmake"]);
    cmake(
        p,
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
    cmake(p, &["--build", "cmake-build", "-j2"]);
    run_binary(&p.dir.join("cmake-build").join(executable));
    true
}

fn run_binary(path: &Path) {
    let out = Command::new(path).output().unwrap();
    assert!(out.status.success(), "{}: {}", path.display(), text(&out));
}

fn cmake(p: &Project, args: &[&str]) -> String {
    let out = Command::new("cmake")
        .args(args)
        .current_dir(&p.dir)
        .env("CC", "clang")
        .env("CXX", "clang++")
        .output()
        .unwrap();
    assert!(out.status.success(), "cmake {args:?}:\n{}", text(&out));
    text(&out)
}
