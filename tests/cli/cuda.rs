use super::support::*;

#[test]
fn cuda_setup_errors_explain_how_to_fix_the_toolchain() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::new("cuda-setup");
    p.remove("src");
    p.write("src/bin/demo.cu", "int main() { return 0; }\n");
    fs::create_dir_all(p.dir.join("toolkit/bin")).unwrap();
    let build = || {
        let out = Command::new(easypp())
            .args(["build", "--release"])
            .current_dir(&p.dir)
            .env("PATH", p.dir.join("toolkit/bin"))
            .output()
            .unwrap();
        assert!(!out.status.success(), "{}", text(&out));
        text(&out)
    };
    let missing = build();
    assert!(
        missing.contains("Install the toolkit or add its bin directory to PATH"),
        "{missing}"
    );
    p.write(
        "toolkit/bin/nvcc",
        r#"#!/bin/sh
if [ "$1" = --list-gpu-code ]; then
  printf 'sm_75\nsm_90\n'
  exit 0
fi
printf 'crt/host_config.h:42: error: #error -- unsupported GNU version!\n' >&2
exit 1
"#,
    );
    fs::set_permissions(
        p.dir.join("toolkit/bin/nvcc"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let incomplete = build();
    assert!(
        incomplete.contains("missing cuda_runtime.h")
            && incomplete.contains("CUDA development files"),
        "{incomplete}"
    );
    p.write("toolkit/include/cuda_runtime.h", "");
    let incomplete = build();
    assert!(
        incomplete.contains("missing libcudart.so")
            && incomplete.contains("CUDA development files"),
        "{incomplete}"
    );
    p.write("toolkit/lib64/libcudart.so", "");
    let unsupported = build();
    assert!(
        unsupported.contains("unsupported GNU version"),
        "{unsupported}"
    );
    assert!(unsupported.contains("set NVCC_CCBIN"), "{unsupported}");

    // NVIDIA's HPC SDK has an nvcc that starts the one of another toolkit.
    p.write(
        "sdk/bin/nvcc",
        "#!/bin/sh\n[ \"$1\" = -dryrun ] && echo \"#\\$ TOP=$TOOLKIT/bin/..\" >&2\nexec \"$TOOLKIT/bin/nvcc\" \"$@\"\n",
    );
    fs::set_permissions(
        p.dir.join("sdk/bin/nvcc"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let out = Command::new(easypp())
        .args(["build", "--release"])
        .current_dir(&p.dir)
        .env("PATH", p.dir.join("sdk/bin"))
        .env("TOOLKIT", p.dir.join("toolkit"))
        .output()
        .unwrap();
    assert!(
        text(&out).contains("unsupported GNU version"),
        "{}",
        text(&out)
    );

    // The failed compile selected nvcc's default with no GPU present.
    p.write(
        "toolkit/bin/nvidia-smi",
        "#!/bin/sh\necho \"Fixture, $GPU\"\n",
    );
    fs::set_permissions(
        p.dir.join("toolkit/bin/nvidia-smi"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let invoke = |gpu: &str, args: &[&str]| {
        let out = Command::new(easypp())
            .args(args)
            .current_dir(&p.dir)
            .env("PATH", p.dir.join("toolkit/bin"))
            .env_remove("CUDA_VISIBLE_DEVICES")
            .env("GPU", gpu)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    for (gpu, code) in [("7.5", "sm_75"), ("9.0", "sm_90")] {
        let info = invoke(gpu, &["info"]);
        assert!(
            info.contains(&format!("CUDA architecture: {code}")),
            "{info}"
        );
    }
    for code in ["sm_75", "default"] {
        invoke("7.5", &["cuda-arch", code]);
        let info = invoke("9.0", &["info", "--no-cache"]);
        assert!(
            info.contains(&format!("CUDA architecture: {code}")),
            "{info}"
        );
    }

    p.write("easypp.conf", "[environment.lab]\n");
    invoke("9.0", &["cuda-arch", "sm_90", "--environment", "lab"]);
    assert!(
        invoke("7.5", &["info", "--environment", "local"]).contains("CUDA architecture: default")
    );
    for args in [
        &["info", "--environment", "lab"][..],
        &["info", "--environment", "lab", "--no-cache", "--release"],
    ] {
        let info = invoke("7.5", args);
        assert!(info.contains("CUDA architecture: sm_90"), "{info}");
    }
}

#[test]
fn cuda_device_link_tracks_an_installed_static_library() {
    if !have("nvcc") || !have("pkg-config") {
        return;
    }
    let p = Project::temporary("cuda-archive");
    p.write("easypp.conf", "pkg_config_prefix = 'sdk'\n")
        .write("sdk/include/solver.h", "__device__ int answer();\n")
        .write(
            "sdk/lib/pkgconfig/solver.pc",
            "prefix=${pcfiledir}/../..\nName: solver\nVersion: 1\nDescription: CUDA solver\n\
             Cflags: -I${prefix}/include\nLibs: -L${prefix}/lib -lsolver\n",
        )
        .write(
            "src/bin/check.cu",
            "#include <solver.h>\n__global__ void solve(int* out) { *out = answer(); }\nint main() {}\n",
        );
    p.ok(&["cuda-arch", "default"]);
    for value in [41, 42] {
        p.write(
            "solver.cu",
            &format!("__device__ int answer() {{ return {value}; }}\n"),
        );
        let out = Command::new("nvcc")
            .args([
                "--lib",
                "-rdc=true",
                "solver.cu",
                "-o",
                "sdk/lib/libsolver.a",
            ])
            .current_dir(&p.dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        let build = p.ok(&["build", "-r"]);
        assert!(build.contains("Device linking"), "{build}");
        let repeat = p.ok(&["build", "-r"]);
        assert!(!repeat.contains("Device linking"), "{repeat}");
    }
}

#[test]
fn cuda_builds_a_library_and_rebuilds_when_a_header_changes() {
    use std::os::unix::fs::PermissionsExt;

    if !have("nvcc") {
        return;
    }
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cuda");
    let p = Project::copy_example(&fixture);
    assert!(p.ok(&["info"]).contains("choose on first CUDA build"));
    let output = Command::new("nvcc")
        .arg("--list-gpu-code")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output));
    let capability: u16 = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .filter_map(|code| code.strip_prefix("sm_")?.parse().ok())
        .min()
        .unwrap();
    let architecture = format!("sm_{capability}");
    p.write(
        "tools/nvidia-smi",
        &format!(
            "#!/bin/sh\nprintf 'Fixture GPU, {}.{}\\n'\n",
            capability / 10,
            capability % 10
        ),
    );
    fs::set_permissions(
        p.dir.join("tools/nvidia-smi"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    // Keep the simulated GPU visible for the entire incremental build sequence.
    let ok = |args: &[&str]| {
        let out = Command::new(easypp())
            .args(args)
            .current_dir(&p.dir)
            .env("PATH", &path)
            .env_remove("CUDA_VISIBLE_DEVICES")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        text(&out)
    };
    let first = ok(&["run", "-j4", "-v"]);
    assert!(first.contains("CUDA runtime"), "{first}");
    assert!(first.contains(&format!("-arch={architecture}")), "{first}");
    assert!(first.contains("Device linking demo"), "{first}");
    assert!(first.contains("-fsanitize=undefined"), "{first}");
    assert!(!first.contains("-fsanitize=address"), "{first}");
    assert!(ok(&["info", "--no-cache"]).contains(&format!("CUDA architecture: {architecture}")));
    let invalid_architecture = p.fails(&["cuda-arch", "sm_9999"]);
    assert!(
        invalid_architecture.contains("unsupported CUDA architecture"),
        "{invalid_architecture}"
    );
    assert!(ok(&["info"]).contains(&format!("CUDA architecture: {architecture}")));
    let noop = ok(&["build", "-j4"]);
    assert!(
        !noop.contains("Compiling") && !noop.contains("Device linking"),
        "{noop}"
    );
    p.write(
        "src/libs/device/answer.cuh",
        "#pragma once\nconstexpr int answer = 40 + 2;\n",
    );
    let rebuilt = ok(&["run", "-j4"]);
    assert!(rebuilt.contains("Compiling src/libs/device/device.cu"));
    assert!(rebuilt.contains("Device linking demo"));
    assert!(rebuilt.contains("CUDA runtime"));
    let host_source = "src/bin/demo.cpp";
    let host_text = fs::read_to_string(p.dir.join(host_source)).unwrap();
    p.write(host_source, &format!("{host_text}\n// Host-only edit.\n"));
    let rebuilt = ok(&["build", "-j4"]);
    assert!(
        rebuilt.contains("Compiling src/bin/demo.cpp") && !rebuilt.contains("Device linking"),
        "{rebuilt}"
    );
    if have("cmake") && have("ninja") {
        ok(&["export-cmake"]);
        let cmake = fs::read_to_string(p.dir.join("CMakeLists.txt")).unwrap();
        assert!(cmake.contains(&format!("CMAKE_CUDA_ARCHITECTURES {capability}")));
        p.write("consumer/CMakeLists.txt", r#"cmake_minimum_required(VERSION 3.25)
project(consumer LANGUAGES CXX)
find_package(p CONFIG REQUIRED PATHS "${CMAKE_CURRENT_SOURCE_DIR}/../prefix" NO_DEFAULT_PATH)
file(GENERATE OUTPUT "options.txt" CONTENT "$<TARGET_GENEX_EVAL:p::device,$<TARGET_PROPERTY:p::device,INTERFACE_LINK_OPTIONS>>")
"#);
        let prefix = p.dir.join("prefix");
        for args in [
            &["-S", ".", "-B", "build-cmake", "-G", "Ninja"][..],
            &["--build", "build-cmake", "-j4"],
            &[
                "--install",
                "build-cmake",
                "--prefix",
                prefix.to_str().unwrap(),
            ],
            &["-S", "consumer", "-B", "build-consumer", "-G", "Ninja"],
        ] {
            let out = Command::new("cmake")
                .args(args)
                .current_dir(&p.dir)
                .env("CC", "clang")
                .env("CXX", "clang++")
                .output()
                .unwrap();
            assert!(out.status.success(), "cmake {args:?}:\n{}", text(&out));
        }
        let options = fs::read_to_string(p.dir.join("build-consumer/options.txt")).unwrap();
        assert!(
            options.contains("-fsanitize=undefined") && !options.contains("address"),
            "{options}"
        );
        let out = Command::new(p.dir.join("build-cmake/demo"))
            .output()
            .unwrap();
        assert!(
            out.status.success() && text(&out).contains("CUDA runtime"),
            "{}",
            text(&out)
        );
    }
    let configured = ok(&["cuda-arch", "default"]);
    assert!(configured.contains("CUDA architecture default") && !configured.contains("Compiling"));
    assert!(ok(&["info"]).contains("CUDA architecture: default"));
    let rebuilt = ok(&["build", "-j4"]);
    assert!(
        rebuilt.contains("Compiling src/libs/device/device.cu"),
        "{rebuilt}"
    );
    assert!(rebuilt.contains("Device linking demo"), "{rebuilt}");
    assert!(!rebuilt.contains("Compiling src/bin/demo.cpp"), "{rebuilt}");
}

/// <nccl.h> includes <cuda_runtime.h>, so host code that only calls NCCL needs
/// the toolkit too, also when it gets the header from one of its libraries.
#[test]
fn nccl_in_cpp_sources_uses_the_cuda_runtime() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::temporary("nccl-host");
    p.write("toolkit/bin/nvcc", "#!/bin/sh\nexit 1\n")
        .write("toolkit/include/cuda_runtime.h", "extern \"C\" int cuda_value();\n")
        .write("toolkit/cudart.c", "int cuda_value(void) { return 40; }\n")
        .write("toolkit/lib64/.keep", "")
        .write(
            "nccl/include/nccl.h",
            "#pragma once\n#include <cuda_runtime.h>\nextern \"C\" int nccl_value();\n",
        )
        .write("nccl/nccl.c", "int nccl_value(void) { return 2; }\n")
        .write("nccl/lib/.keep", "")
        .write(
            "nccl/pkgconfig/nccl.pc",
            "prefix=${pcfiledir}/..\nName: nccl\nDescription: fixture\nVersion: 2\nCflags: -I${prefix}/include\nLibs: -L${prefix}/lib -lnccl\n",
        );
    fs::set_permissions(
        p.dir.join("toolkit/bin/nvcc"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    for (source, library) in [
        ("toolkit/cudart.c", "toolkit/lib64/libcudart.so"),
        ("nccl/nccl.c", "nccl/lib/libnccl.so"),
    ] {
        let out = Command::new("cc")
            .args(["-shared", "-fPIC", "-o"])
            .arg(p.dir.join(library))
            .arg(p.dir.join(source))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
    }
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("toolkit/bin"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let run = || {
        let out = Command::new(easypp())
            .args(["run", "--release"])
            .current_dir(&p.dir)
            .env("PATH", &path)
            .env("PKG_CONFIG_LIBDIR", p.dir.join("nccl/pkgconfig"))
            .env_remove("PKG_CONFIG_PATH")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
    };
    let main = "int main() { return cuda_value() + nccl_value() != 42; }\n";
    p.write("src/bin/app.cpp", &format!("#include <nccl.h>\n{main}"));
    run();

    p.write(
        "src/libs/comm/comm.h",
        "#pragma once\n#include <nccl.h>\nint comm();\n",
    )
    .write(
        "src/libs/comm/comm.cpp",
        "#include \"comm.h\"\nint comm() { return cuda_value() + nccl_value(); }\n",
    )
    .write(
        "src/bin/app.cpp",
        "#include \"comm/comm.h\"\nint main() { return comm() + cuda_value() != 82; }\n",
    );
    run();
}

fn build_without_toolkit(project: &Project) -> impl Fn(&[&str]) -> Output {
    // The PATH has the compiler and linker, but no nvcc.
    let tools = project.dir.join("tools");
    fs::create_dir_all(&tools).unwrap();
    for name in [
        "cc", "c++", "gcc", "g++", "clang", "clang++", "ar", "ld", "as", "python3",
    ] {
        if let Some(path) = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join(name))
            .find(|path| path.is_file())
        {
            std::os::unix::fs::symlink(path, tools.join(name)).unwrap();
        }
    }
    move |args| {
        Command::new(easypp())
            .args(["build", "--release"])
            .args(args)
            .current_dir(&project.dir)
            .env("PATH", &tools)
            .env("PKG_CONFIG_LIBDIR", project.dir.join("nccl"))
            .env_remove("PKG_CONFIG_PATH")
            .output()
            .unwrap()
    }
}

#[test]
fn option_selects_cuda_for_existing_cpp_sources() {
    let p = Project::temporary("cuda-option");
    let config =
        "[options]\ngpu = { cuda_sources = ['src/libs/math', 'src/bin/demo/kernel.cpp'] }\n";
    p.write("easypp.conf", config)
        .write("src/libs/math/answer.hpp", "int answer();\n")
        .write(
            "src/libs/math/answer.cpp",
            r#"#include "answer.hpp"
#ifdef WITH_GPU
__device__ int device_answer() { return 42; }
#endif
int answer() { return 42; }
"#,
        )
        .write(
            "src/bin/demo/kernel.cpp",
            r#"#ifdef WITH_GPU
__device__ int device_answer();
__global__ void kernel(int* result) { *result = device_answer(); }
#endif
"#,
        )
        .write(
            "src/bin/demo/main.cpp",
            r#"#include <math/answer.hpp>
#ifdef __CUDACC__
#error Only kernel.cpp needs CUDA here
#endif
int main() { return answer() != 42; }
"#,
        );
    let cpu = build_without_toolkit(&p);
    let first = cpu(&[]);
    assert!(first.status.success(), "{}", text(&first));
    let missing = cpu(&["--with", "gpu"]);
    assert!(
        !missing.status.success() && text(&missing).contains("CUDA sources require nvcc"),
        "{}",
        text(&missing)
    );
    assert!(p.ok(&["options", "gpu"]).contains("compiles as CUDA"));
    if !have("nvcc") {
        return;
    }
    p.ok(&["cuda-arch", "default", "--with", "gpu"]);
    let gpu = p.ok(&["build", "-r", "--with", "gpu", "--report"]);
    assert!(gpu.contains("Device linking demo"), "{gpu}");
    let db = || fs::read_to_string(p.dir.join("compile_commands.json")).unwrap();
    assert!(db().contains("nvcc"));
    let report = "build/release/build-report.json";
    let recorded = fs::read_to_string(p.dir.join(report)).unwrap();
    assert!(
        recorded.contains("src/bin/demo/kernel.cpp")
            && recorded.contains("src/libs/math/answer.cpp"),
        "{recorded}"
    );
    let repeat = p.ok(&["build", "-r", "--with", "gpu", "--frozen", report]);
    assert!(
        !repeat.contains("Compiling") && !repeat.contains("Device linking"),
        "{repeat}"
    );
    let changed_flags = Command::new(easypp())
        .current_dir(&p.dir)
        .args(["build", "-r", "--with", "gpu", "--frozen", report])
        .env("NVCC_APPEND_FLAGS", "--extended-lambda")
        .output()
        .unwrap();
    assert!(
        !changed_flags.status.success() && text(&changed_flags).contains("NVCC_APPEND_FLAGS"),
        "{}",
        text(&changed_flags)
    );
    p.ok(&["run", "-r", "--with", "gpu"]);
    if have("clang-tidy") {
        let lint = p.ok(&["lint", "-r", "--with", "gpu"]);
        assert!(lint.contains("Linting src/bin/demo/main.cpp"), "{lint}");
        assert!(!lint.contains("Linting src/bin/demo/kernel.cpp"), "{lint}");
        assert!(!lint.contains("Linting src/libs/math/answer.cpp"), "{lint}");
    }
    p.ok(&["export-cmake", "--with", "gpu"]);
    if have("cmake") && have("ninja") {
        for args in [
            &[
                "-S",
                ".",
                "-B",
                "build-cmake",
                "-G",
                "Ninja",
                "-DCMAKE_BUILD_TYPE=Release",
            ][..],
            &["--build", "build-cmake"],
        ] {
            let out = Command::new("cmake")
                .args(args)
                .current_dir(&p.dir)
                .output()
                .unwrap();
            assert!(out.status.success(), "cmake {args:?}: {}", text(&out));
        }
    }
    p.write(
        "easypp.conf",
        &config.replace(", 'src/bin/demo/kernel.cpp'", ""),
    );
    let changed = p.fails(&["build", "-r", "--with", "gpu", "--frozen", report]);
    assert!(changed.contains("cuda_sources"), "{changed}");
    p.write("easypp.conf", config);
    let back = cpu(&[]);
    assert!(back.status.success(), "{}", text(&back));
    assert!(!db().contains("nvcc"));
    assert!(text(&back).contains("Compiling src/libs/math/answer.cpp"));
    assert!(!text(&back).contains("Device linking"));
}

#[test]
fn nvcc_environment_changes_rebuild_existing_cpp_sources() {
    if !have("nvcc") {
        return;
    }
    let p = Project::temporary("nvcc-env");
    p.write(
        "easypp.conf",
        "[options]\ngpu = { cuda_sources = ['src'] }\n",
    )
    .write(
        "src/bin/check.cpp",
        "#include <cstdio>\nint main() { std::printf(\"result=%d\\n\", RESULT); }\n",
    );
    p.ok(&["cuda-arch", "--with", "gpu", "default"]);
    for value in [41, 42] {
        let out = Command::new(easypp())
            .current_dir(&p.dir)
            .args(["run", "-r", "--with", "gpu"])
            .env("NVCC_PREPEND_FLAGS", format!("-DRESULT={value}"))
            .output()
            .unwrap();
        assert!(
            out.status.success() && text(&out).contains(&format!("result={value}")),
            "{}",
            text(&out)
        );
    }
}

#[test]
fn cuda_guard_in_vendor_header_follows_project_option() {
    let project = Project::temporary("vendor-cuda");
    project
        .write(
            "easypp.conf",
            "[options]\ncuda = { define = 'ENABLE_CUDA' }\n\
             [[compile]]\npath = 'src'\nflags = ['-Ivendor']\n",
        )
        .write("vendor/adapter.h", "#include <cuda_runtime_api.h>\n")
        .write("src/bin/config.h", "#ifdef ENABLE_CUDA\n#define ENABLE_GPU 1\n#endif\n")
        .write(
            "src/bin/app.cpp",
            "#include \"config.h\"\n#ifdef ENABLE_GPU\n#include <adapter.h>\n#endif\nint main() {}\n",
        );
    let build = build_without_toolkit(&project);
    for generated in [false, true] {
        if generated {
            project.write(
                "easypp/generate.py",
                "import sys\nif sys.argv[1] == 'plan': print('[]')\n",
            );
        }
        let out = build(&[]);
        assert!(
            out.status.success(),
            "generated={generated}: {}",
            text(&out)
        );
        let out = build(&["--with", "cuda"]);
        assert!(!out.status.success(), "generated={generated}");
        assert!(
            text(&out).contains("CUDA sources require nvcc"),
            "{}",
            text(&out)
        );
    }
}

#[test]
fn inactive_cuda_packages_stay_out_of_links_and_installs() {
    let p = Project::temporary("gpu-packages");
    p.write(
        "easypp.conf",
        "[options]\naccel = false\n[[compile]]\npath = 'src'\nflags = ['-Ivendor']\n",
    )
    .write("src/bin/app.cpp", "#include <sim/sim.h>\nint main() {}\n")
    .write("src/libs/sim/sim.cpp", "#include \"sim.h\"\n")
    .write(
        "src/libs/sim/sim.h",
        "#ifdef WITH_ACCEL\n#define ENABLE_GPU\n#endif\n\
         #ifdef ENABLE_GPU\n#include <adapter.h>\n#endif\n",
    )
    .write(
        "vendor/adapter.h",
        "#include <driver_types.h>\n#include <cublas_v2.h>\n",
    );
    for (lib, header) in [("cuda", "driver_types.h"), ("cublas", "cublas_v2.h")] {
        p.write(&format!("sdk/{lib}/{header}"), "")
            .write(&format!("sdk/lib{lib}.a"), "!<arch>\n")
            .write(
                &format!("sdk/{lib}.pc"),
                &format!(
                    "Name: {lib}\nDescription: fixture\nVersion: 1\n\
                     Cflags: -I${{pcfiledir}}/{lib}\nLibs: -L${{pcfiledir}} -l{lib}\n"
                ),
            );
    }
    let run = |args: &[&str]| {
        let out = Command::new(easypp())
            .args(["-r", "-v"])
            .args(args)
            .current_dir(&p.dir)
            .env("PKG_CONFIG_LIBDIR", p.dir.join("sdk"))
            .env_remove("PKG_CONFIG_PATH")
            .env_remove("DESTDIR")
            .output()
            .unwrap();
        let log = text(&out);
        assert!(out.status.success(), "{log}");
        log
    };
    for (flag, enabled) in [("--without", false), ("--with", true)] {
        let prefix = p.dir.join(flag);
        let log = run(&[
            "install",
            flag,
            "accel",
            "--prefix",
            prefix.to_str().unwrap(),
        ]);
        let pc = fs::read_to_string(prefix.join("lib/pkgconfig/sim.pc")).unwrap();
        let cmake = fs::read_to_string(prefix.join("lib/cmake/p/pConfig.cmake")).unwrap();
        for lib in ["cuda", "cublas"] {
            let link = format!("-l{lib}");
            assert_eq!(
                log.split_whitespace().any(|arg| arg == link),
                enabled,
                "{log}"
            );
            assert_eq!(pc.contains(lib), enabled, "{pc}");
            assert_eq!(cmake.contains(lib), enabled, "{cmake}");
        }
    }
    // The driver is also needed by an unguarded source. Only cuBLAS is inactive.
    p.write(
        "src/bin/other.cpp",
        "#include <driver_types.h>\nint main() {}\n",
    );
    let log = run(&["build", "--without", "accel"]);
    assert!(log.contains("-lcuda") && !log.contains("-lcublas"), "{log}");
}

/// Portable codes include CUDA behind a macro. A machine without the toolkit
/// must build them while the macro is off.
#[test]
fn switched_off_cuda_code_needs_no_toolkit() {
    let project = Project::temporary("cuda-off");
    let build = build_without_toolkit(&project);
    // NCCL can be installed without the toolkit that its header needs.
    project
        .write("nccl/nccl.h", "#include <cuda_runtime.h>\n")
        .write(
            "nccl/nccl.pc",
            "Name: nccl\nDescription: fixture\nVersion: 2\nCflags: -I${pcfiledir}\n",
        );
    for header in ["cuda_runtime.h", "cuda_runtime_api.h", "nccl.h"] {
        project.write(
            "src/bin/app.cpp",
            &format!("#ifdef HAVE_CUDA\n#include <{header}>\n#endif\nint main() {{ return 0; }}\n"),
        );
        let out = build(&[]);
        assert!(out.status.success(), "{header}: {}", text(&out));

        project.write(
            "easypp.conf",
            "[[compile]]\npath = 'src/bin'\nflags = ['-DHAVE_CUDA']\n",
        );
        let out = build(&[]);
        assert!(!out.status.success(), "{header}");
        assert!(
            text(&out).contains("CUDA sources require nvcc"),
            "{header}: {}",
            text(&out)
        );
        project.remove("easypp.conf");
    }
}
