use super::support::*;

const GBA_EXAMPLE: &str = "embedded/arm/gba-tiles";

#[test]
#[ignore = "fetches libgba from GitHub and needs LLVM, CMake and Python Pillow"]
fn gba_example_builds_with_installed_libgba() {
    let project = Project::copy_example(&example_path(GBA_EXAMPLE));
    let work = project.dir.parent().unwrap();
    let sdk = work.join("sdk");
    let llvm = std::env::var_os("GBA_LLVM").unwrap_or_else(|| "/usr".into());
    let path = std::env::join_paths(
        [Path::new(&llvm).join("bin"), work.join("libgba/tools")]
            .into_iter()
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let install = Command::new("sh")
        .current_dir(work)
        .env("GBA_LLVM", llvm)
        .env("PATH", &path)
        .args(["-ec", r#"
git init -q libgba
git -C libgba fetch --depth=1 https://github.com/tarcisiofischer/libgba.git 9e635189abe495ccce5b0bafc13b3f436dde0408
git -C libgba checkout --detach FETCH_HEAD
cmake -S libgba -B sdk-build -DLIBGBA_BUILD_TXT=OFF \
    --toolchain "$PWD/libgba/cmake/gba-toolchain.cmake" --install-prefix "$PWD/sdk"
cmake --build sdk-build
cmake --install sdk-build
"#])
        .output()
        .unwrap();
    assert!(install.status.success(), "libgba: {}", text(&install));

    // Relocate only the temporary copy. The example uses a system SDK by default.
    let board = "src/firmware/gba/board.toml";
    let config = fs::read_to_string(project.dir.join(board)).unwrap();
    project.write(
        board,
        &config.replace("/usr/", &format!("{}/", sdk.display())),
    );
    board_command(&project, &path, &["info", "--check"]);
    let build = || board_command(&project, &path, &["build", "--board", "gba"]);
    build();
    assert!(project.exists("build/debug/gen/project/src/firmware/gba/spritesheet_wave.inc"));
    let rom = project.dir.join("build/firmware/gba/debug/firmware.gba");
    assert!(fs::metadata(rom).unwrap().len() > 0);
    assert!(!build().contains("Generating"));
}

const MOS_EXAMPLES: &[(&str, &str, &str, &[u8])] = &[
    ("embedded/6502/nes-color-cycle", "nes", "nes", b"NES\x1a"),
    ("embedded/6502/c64-raster", "c64", "prg", b"\x01\x08"),
    ("embedded/6502/atari-trail", "atari8", "xex", b"\xff\xff"),
    ("embedded/6502/cx16-strings", "cx16", "prg", b"\x01\x08"),
];

#[test]
#[ignore = "downloads a pinned LLVM-MOS toolchain from GitHub"]
fn examples_build_with_pinned_llvm_mos() {
    let sdk = tempfile::tempdir().unwrap();
    let work = sdk.path();
    // Use an installed toolchain when MOS_TOOLCHAIN names one; otherwise
    // download the pinned llvm-mos release and verify its sha256.
    let bin = match std::env::var_os("MOS_TOOLCHAIN") {
        Some(dir) => PathBuf::from(dir).join("bin"),
        None => {
            let install = Command::new("sh")
                .current_dir(work)
                .args(["-ec", r#"
                    curl -sSL --fail -o llvm-mos.tar.xz \
                        https://github.com/llvm-mos/llvm-mos-sdk/releases/download/v23.0.1/llvm-mos-linux.tar.xz
                    echo "bd76dd5a826b83e438bf55dbdd512d65d4600ba80fda919dca633cad76f023cc  llvm-mos.tar.xz" | sha256sum -c -
                    tar -xf llvm-mos.tar.xz
                "#])
                .output()
                .unwrap();
            assert!(install.status.success(), "llvm-mos: {}", text(&install));
            work.join("llvm-mos/bin")
        }
    };
    let path = std::env::join_paths(
        [bin]
            .into_iter()
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    for &(example, board, extension, signature) in MOS_EXAMPLES {
        let project = Project::copy_example(&example_path(example));
        board_command(&project, &path, &["info", "--check"]);
        let build = || board_command(&project, &path, &["build", "--board", board]);
        build();
        let image = project
            .dir
            .join(format!("build/firmware/{board}/debug/firmware.elf"));
        let rom = image.with_extension(extension);
        // A valid image header alone does not guarantee that the startup
        // library was linked. LLVM-MOS keeps the symbols in a companion ELF.
        let symbols = Command::new("llvm-nm")
            .env("PATH", &path)
            .arg(image.with_extension("elf.elf"))
            .output()
            .unwrap();
        assert!(
            symbols.status.success() && text(&symbols).contains(" T __do_init_stack"),
            "{example}: missing stack initialization\n{}",
            text(&symbols)
        );
        let linked = fs::read(image).unwrap();
        assert!(
            linked.starts_with(signature),
            "{example}: invalid {extension} header"
        );
        assert_eq!(fs::read(&rom).unwrap(), linked);
        assert!(!build().contains("Copying"));
        fs::remove_file(&rom).unwrap();
        let restored = build();
        assert!(!restored.contains("Linking"), "{restored}");
        assert_eq!(fs::read(&rom).unwrap(), linked);
    }
}

fn board_command(project: &Project, path: &std::ffi::OsStr, args: &[&str]) -> String {
    let out = Command::new(easypp())
        .current_dir(&project.dir)
        .env("PATH", path)
        .args(args)
        .output()
        .unwrap();
    let log = text(&out);
    assert!(out.status.success(), "{log}");
    log
}

/// The catalog example for the Windows MSVC ABI, cross-built against a Windows SDK.
#[test]
fn msvc_example_builds_a_windows_executable() {
    let example = example_path("packages/msvc/windows-checksum");
    if !example.join("src").is_dir() {
        unavailable("packages/msvc/windows-checksum in the catalog revision");
        return;
    }
    if !msvc_available() {
        return;
    }
    let Some(sdk) = msvc_sdk() else {
        return;
    };
    let project = Project::copy_example(&example);
    let out = project.run(&[
        "build",
        "--release",
        "--target",
        "x86_64-pc-windows-msvc",
        "--sysroot",
        sdk.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", text(&out));
    let refused = project.run(&["run", "--release", "--target", "x86_64-pc-windows-msvc"]);
    assert!(
        refused.status.code() == Some(1)
            && text(&refused).contains("Run the .exe on Windows or with Wine"),
    );
    let exes = outputs_with_extension(&project.dir.join("build"), "exe");
    assert!(!exes.is_empty(), "no .exe output");
    for exe in exes {
        assert!(
            fs::read(&exe).unwrap().starts_with(b"MZ"),
            "{} is not a PE file",
            exe.display()
        );
    }
}

/// The target and the two commands the catalog runs for a package-provider
/// example: one provisioning build, then the same build with `--no-provision`.
fn provider_plan(provider: &str) -> (&'static str, Vec<Vec<&'static str>>) {
    let target = if provider == "msvc" {
        "x86_64-pc-windows-msvc"
    } else {
        "x86_64-w64-mingw32.static"
    };
    let first = if matches!(provider, "mxe" | "msvc") {
        vec!["build", "--release", "--target", target]
    } else {
        vec!["run", "--release"]
    };
    let mut reuse = first.clone();
    reuse.push("--no-provision");
    (target, vec![first, reuse])
}

/// The plan for every package provider, asserted without a toolchain so all
/// CI jobs execute it.
#[test]
fn msvc_provider_plan_cross_builds_then_reuses() {
    let (target, plan) = provider_plan("msvc");
    assert_eq!(target, "x86_64-pc-windows-msvc");
    assert_eq!(
        plan[0],
        ["build", "--release", "--target", "x86_64-pc-windows-msvc"]
    );
    assert_eq!(
        plan[1],
        [
            "build",
            "--release",
            "--target",
            "x86_64-pc-windows-msvc",
            "--no-provision",
        ]
    );
    let (target, plan) = provider_plan("mxe");
    assert_eq!(target, "x86_64-w64-mingw32.static");
    assert_eq!(
        plan[0],
        [
            "build",
            "--release",
            "--target",
            "x86_64-w64-mingw32.static"
        ]
    );
    let (_, plan) = provider_plan("conan");
    assert_eq!(plan[0], ["run", "--release"]);
    assert_eq!(plan[1], ["run", "--release", "--no-provision"]);
}

#[test]
fn examples_build_and_pass_their_tests() {
    fn directories(dir: &Path) -> impl Iterator<Item = PathBuf> + use<> {
        fs::read_dir(dir)
            .unwrap_or_else(|error| {
                panic!("cannot read example catalog {}: {error}", dir.display())
            })
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.is_dir() && !path.file_name().unwrap().to_string_lossy().starts_with('.')
            })
    }

    let mut examples: Vec<_> = directories(&example_path(""))
        .flat_map(|kind| directories(&kind))
        .flat_map(|library| directories(&library))
        // Dedicated tests install the SDKs for these boards.
        .filter(|path| path != &example_path(GBA_EXAMPLE))
        .filter(|path| !MOS_EXAMPLES.iter().any(|(name, ..)| path.ends_with(name)))
        .filter(|path| path.join("src").is_dir() && path != &example_path("default/cli/hello"))
        .collect();
    examples.sort();
    assert!(!examples.is_empty());
    let mut failures = Vec::new();
    for example in examples {
        let name = example.file_name().unwrap().to_string_lossy();
        eprintln!("Checking example {name}");
        let hydrogen = example == example_path("hpc/inq/hydrogen");
        if hydrogen && !package("inq") {
            continue;
        }
        let project = Project::copy_example(&example);
        if example == example_path("desktop/generators/player") {
            // Player reads the library and its generator from ../states/sdk.
            let states = Project::copy_example(&example.with_file_name("states"));
            let sdk = project.dir.with_file_name("states").join("sdk");
            let prefix = sdk.to_str().unwrap();
            let install = [
                "install",
                "--release",
                "--linkage",
                "shared",
                "--prefix",
                prefix,
            ];
            if let Err(failure) = check_example(&states, &[install.to_vec()]) {
                failures.push(format!("{name}: {failure}"));
                continue;
            }
        }
        let mut removed_target = false;
        if project.exists("src/kernel-module") {
            let release = Command::new("uname").arg("-r").output().unwrap();
            let headers = Path::new("/lib/modules")
                .join(String::from_utf8_lossy(&release.stdout).trim())
                .join("build/Makefile");
            if !have("make") || !headers.is_file() {
                note(&format!(
                    "Checking only the user-space targets in {name}; kernel build tools or headers are missing"
                ));
                project.remove("src/kernel-module");
                removed_target = true;
            }
        }
        if project.exists("src/firmware")
            && !(have("arm-none-eabi-gcc") && have("arm-none-eabi-g++"))
        {
            note(&format!(
                "Checking only the host targets in {name}; the bare-metal toolchain is missing"
            ));
            project.remove("src/firmware");
            removed_target = true;
        }
        if removed_target
            && ![
                "src/bin",
                "src/libs",
                "src/tests",
                "src/kernel-module",
                "src/firmware",
            ]
            .iter()
            .any(|dir| project.exists(dir))
        {
            note(&format!(
                "Skipping {name}; no host targets remain after removing unsupported targets"
            ));
            continue;
        }
        let mut commands = vec![vec!["build", "-j4"], vec!["test", "-j4"]];
        if hydrogen {
            // Keep the debug build check. Run the numerical test with the
            // release INQ stack (Open MPI's memory patcher conflicts with ASan).
            commands[1].push("--release");
        } else if let Ok(relative) = example.strip_prefix(example_path("packages")) {
            let provider = relative.iter().next().unwrap().to_str().unwrap();
            let (target, plan) = provider_plan(provider);
            let available = match provider {
                "conan" => have("conan"),
                "vcpkg" => easypp_deps::dependency::vcpkg_program().is_some(),
                "spack" => have("spack"),
                "mxe" => std::env::var_os("MXE_ROOT").is_some() || have(&format!("{target}-gcc")),
                "msvc" => msvc_available(),
                _ => panic!("unknown package example provider {provider}"),
            };
            if !available {
                note(&format!(
                    "Skipping {name} because {provider} is unavailable"
                ));
                continue;
            }
            commands = plan;
        } else if project.exists("conanfile.txt") {
            for args in &mut commands {
                args.push("--release");
            }
        }
        if matches!(
            name.as_ref(),
            "blockfall"
                | "life"
                | "asio-kv"
                | "qt-tasks"
                | "weather-report"
                | "sensor-log"
                | "thermostat"
                | "text-video"
                | "bus-counter"
                | "states"
                | "player"
        ) && example != example_path("hpc/cuda/life")
        {
            if have("clang-format") {
                commands.push(vec!["fmt", "--check"]);
            }
            if have("clang-tidy") {
                commands.push(vec!["lint", "-j4"]);
            }
        }
        if let Err(failure) = check_example(&project, &commands) {
            failures.push(format!("{name}: {failure}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// Decide which prerequisites are available before running the example.
// Diagnostics include arbitrary compiler input and test program output.
fn check_example(project: &Project, commands: &[Vec<&str>]) -> Result<(), String> {
    for args in commands {
        let out = project.run(args);
        if !out.status.success() {
            return Err(format!("easypp {args:?}\n{}", text(&out)));
        }
    }
    Ok(())
}

#[test]
fn example_diagnostics_cannot_turn_failures_into_skips() {
    for message in [
        "required input was not found",
        "required input missing",
        "tests require nvcc",
        "error: test requires easypp_imaginary_package_497",
        "is not part of the project. If it belongs to a library",
    ] {
        let project = Project::temporary("failed-example");
        project.write("src/bin/broken.cpp", &format!("#error {message}\n"));
        let error = check_example(&project, &[vec!["build", "--release"]]).unwrap_err();
        assert!(error.contains(message), "{error}");

        project.remove("src/bin");
        project.write(
            "src/tests/verify.c",
            &format!(
                r#"#include <stdio.h>
int main(void) {{ fputs("{message}", stderr); return 1; }}
"#
            ),
        );
        let error = check_example(&project, &[vec!["test", "--release"]]).unwrap_err();
        assert!(error.contains(message), "{error}");
    }
}
