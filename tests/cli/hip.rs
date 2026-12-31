use super::support::*;

#[test]
fn hip_requires_rocm_only_for_selected_sources() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::temporary("hip-setup");
    p.write("src/bin/demo.hip", "int main() {}\n")
        .write("src/bin/cpu.cpp", "int main() {}\n")
        .write(
            "easypp.conf",
            "[options]\ngpu = { paths = ['src/bin/demo.hip'] }\n",
        );
    fs::create_dir_all(p.dir.join("rocm/bin")).unwrap();
    let info = |args: &[&str]| {
        Command::new(easypp())
            .arg("info")
            .args(args)
            .current_dir(&p.dir)
            .env("PATH", p.dir.join("rocm/bin"))
            .env_remove("HIP_PATH")
            .env_remove("ROCM_PATH")
            .env_remove("HIP_PLATFORM")
            .output()
            .unwrap()
    };
    p.write(
        "src/thirdparty/tools/demo.cpp",
        "#include <hip/hip_runtime.h>\nint main() {}\n",
    );
    let cpu = info(&[]);
    assert!(cpu.status.success(), "{}", text(&cpu));
    let check = |message: &str| {
        let out = info(&["--with", "gpu"]);
        assert!(
            !out.status.success() && text(&out).contains(message),
            "{}",
            text(&out)
        );
    };
    check("HIP sources require hipcc");
    p.write(
        "src/bin/cpu.cpp",
        "#include <hip/hip_runtime_api.h>\nint main() {}\n",
    );
    let host = info(&[]);
    assert!(
        !host.status.success() && text(&host).contains("HIP sources require hipcc"),
        "{}",
        text(&host)
    );
    p.write("src/bin/cpu.cpp", "int main() {}\n");
    p.write("rocm/bin/hipcc", "#!/bin/sh\nexit 1\n");
    fs::set_permissions(
        p.dir.join("rocm/bin/hipcc"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    check("missing hip/hip_runtime.h");
    p.write("rocm/include/hip/hip_runtime.h", "");
    check("missing libamdhip64.so");
    p.write("rocm/lib64/libamdhip64.so", "");
    let gpu = info(&["--with", "gpu"]);
    assert!(
        gpu.status.success() && text(&gpu).contains("HIP runtime"),
        "{}",
        text(&gpu)
    );
}

#[test]
fn conditional_hip_header_does_not_enable_its_own_platform_macro() {
    let p = Project::temporary("hip-guard");
    p.write("src/bin/cpu.cpp", "#include <adapter.hpp>\nint main() {}\n")
        .write(
            "src/thirdparty/adapter.hpp",
            "#ifdef __HIP_PLATFORM_AMD__\n#include <hip/hip_runtime.h>\n#endif\n",
        );
    let info = p.ok(&["info"]);
    assert!(!info.contains("HIP runtime"), "{info}");
}

#[test]
fn hip_library_links_into_cpp_and_tracks_headers_and_driver_flags() {
    if !have("hipcc") {
        return;
    }
    let mut p =
        Project::copy_example(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hip"));
    // Use the fixture name so that the package would collide with ROCm's hip::device.
    let hip = p.dir.with_file_name("hip");
    fs::rename(&p.dir, &hip).unwrap();
    p.dir = hip;
    let first = p.ok(&["run", "-v"]);
    for expected in [
        "hipcc -std=c++20",
        "-lamdhip64",
        "-fsanitize=undefined",
        "42",
    ] {
        assert!(first.contains(expected), "{first}");
    }
    assert!(
        !first.contains("nvcc") && !first.contains("-fsanitize=address"),
        "{first}"
    );
    let noop = p.ok(&["build", "--report"]);
    let report = read_json(p.dir.join("build/debug/build-report.json"));
    assert!(
        report["compilers"]["hip"]["driver"]
            .as_str()
            .unwrap()
            .ends_with("/hipcc")
    );
    assert!(report["compilers"]["cuda"].is_null());
    assert!(
        !noop.contains("Compiling") && !noop.contains("Linking"),
        "{noop}"
    );
    p.write(
        "src/libs/device/answer.hpp",
        "#pragma once\nconstexpr int answer = 43;\n",
    );
    let rebuilt = p.ok(&["run"]);
    assert!(
        rebuilt.contains("Compiling src/libs/device/device.hip")
            && rebuilt.lines().any(|line| line == "43"),
        "{rebuilt}"
    );
    let changed = Command::new(easypp())
        .current_dir(&p.dir)
        .arg("build")
        .env("HIPCC_COMPILE_FLAGS_APPEND", "-DTEST_HIP=1")
        .output()
        .unwrap();
    assert!(
        changed.status.success() && text(&changed).contains("Compiling src/libs/device/device.hip"),
        "{}",
        text(&changed)
    );
    p.ok(&["export-cmake"]);
    let pc = fs::read_to_string(p.dir.join("cmake/device.pc.in")).unwrap();
    assert!(
        pc.contains("-lamdhip64") && !pc.contains("__HIP_PLATFORM_AMD__"),
        "{pc}"
    );
    let bin = fs::read_to_string(p.dir.join("src/bin/CMakeLists.txt")).unwrap();
    assert!(bin.contains("LINKER_LANGUAGE CXX"), "{bin}");
    let cmake = fs::read_to_string(p.dir.join("CMakeLists.txt")).unwrap();
    assert!(
        cmake.contains("LANGUAGES C CXX HIP") && cmake.contains("find_package(hip REQUIRED)"),
        "{cmake}"
    );
    assert!(cmake.contains("project(hip_project "), "{cmake}");
    if have("cmake") && have("ninja") && have("hipconfig") {
        let prefix = Command::new("hipconfig")
            .arg("--rocmpath")
            .output()
            .unwrap();
        assert!(prefix.status.success(), "{}", text(&prefix));
        let prefix = String::from_utf8(prefix.stdout).unwrap();
        for args in [
            &[
                "-S",
                ".",
                "-B",
                "out",
                "-G",
                "Ninja",
                "-DCMAKE_HIP_ARCHITECTURES=gfx1030",
            ][..],
            &["--build", "out"],
        ] {
            let out = Command::new("cmake")
                .args(args)
                .current_dir(&p.dir)
                .env("CMAKE_PREFIX_PATH", prefix.trim())
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", text(&out));
        }
        let out = Command::new(p.dir.join("out/demo")).output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
        assert_eq!(out.stdout, b"43\n");
    }
}
