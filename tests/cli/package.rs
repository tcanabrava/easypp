use super::support::*;

fn demo(test: &str) -> Project {
    let project = Project::temporary(test);
    project
        .write(
            "src/libs/answer/answer.hpp",
            "#include \"detail/offset.inl\"\nint answer();\n",
        )
        .write(
            "src/libs/answer/detail/offset.inl",
            "inline constexpr int offset = 1;\n",
        )
        .write(
            "src/libs/answer/answer.cpp",
            "int answer() { return 42; }\n",
        )
        .write(
            "src/bin/demo.cpp",
            "#include \"answer/answer.hpp\"\nint main() { return answer() != 42; }\n",
        )
        .write("data/demo.desktop", "[Desktop Entry]\nName=Demo\n")
        .write("easypp.conf", "version = \"1.2.3\"\n");
    project
}

fn listing(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(args[0])
        .args(&args[1..])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{} {args:?}: {}",
        dir.display(),
        text(&out)
    );
    text(&out)
}

/// File names from tar, unzip or dpkg-deb listings.
fn names(listing: &str) -> Vec<String> {
    listing
        .lines()
        .map(|line| {
            let name = if line.starts_with(['-', 'd', 'l']) && line.contains(' ') {
                line.split_whitespace().last().unwrap_or(line)
            } else {
                line
            };
            name.trim_start_matches("./").to_string()
        })
        .collect()
}

fn check_installed(listing: &str) {
    let names = names(listing);
    for expected in [
        "usr/",
        "usr/bin/demo",
        "usr/include/answer/answer.hpp",
        "usr/include/answer/detail/offset.inl",
        "usr/lib/cmake/p/pConfig.cmake",
        "usr/lib/libanswer.so",
        "usr/lib/pkgconfig/answer.pc",
        "usr/share/applications/demo.desktop",
    ] {
        assert!(
            names.iter().any(|name| name == expected),
            "missing {expected} in {listing}"
        );
    }
}

fn check_checksum(package: &Path) {
    let sidecar = PathBuf::from(format!("{}.sha256", package.display()));
    let name = package.file_name().unwrap().to_string_lossy();
    let sum = listing(package.parent().unwrap(), &["sha256sum", &name]);
    let digest = sum.split_whitespace().next().unwrap();
    assert_eq!(
        fs::read_to_string(&sidecar).unwrap(),
        format!("{digest}  {name}\n")
    );
}

/// Read the members of a Debian ar archive.
fn ar_members(deb: &[u8]) -> Vec<(String, Vec<u8>)> {
    assert_eq!(&deb[..8], b"!<arch>\n");
    let mut members = Vec::new();
    let mut offset = 8;
    while offset < deb.len() {
        let header = &deb[offset..offset + 60];
        assert_eq!(&header[58..], b"\x60\n");
        let name = String::from_utf8_lossy(&header[..16]).trim().to_string();
        let size: usize = String::from_utf8_lossy(&header[48..58])
            .trim()
            .parse()
            .unwrap();
        let start = offset + 60;
        members.push((name, deb[start..start + size].to_vec()));
        offset = start + size + size % 2;
    }
    members
}

#[test]
fn packages_the_staged_installation_with_checksums() {
    let project = demo("package");
    // Neither the builder's account nor its umask may reach the packages.
    let out = Command::new("sh")
        .args(["-c", "umask 077; exec \"$0\" \"$@\"", easypp()])
        .args([
            "package",
            "--format",
            "tar.zst",
            "--format",
            "zip",
            "--format",
            "deb",
            "--format",
            "deb",
            "--release",
            "--linkage",
            "shared",
        ])
        .current_dir(&project.dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let output = project.dir.join("build/packages");
    let mut written: Vec<_> = fs::read_dir(&output)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    written.sort();
    assert_eq!(
        written,
        [
            "p-1.2.3.tar.zst",
            "p-1.2.3.tar.zst.sha256",
            "p-1.2.3.zip",
            "p-1.2.3.zip.sha256",
            "p_1.2.3_amd64.deb",
            "p_1.2.3_amd64.deb.sha256",
        ]
    );
    for name in ["p-1.2.3.tar.zst", "p-1.2.3.zip", "p_1.2.3_amd64.deb"] {
        check_checksum(&output.join(name));
    }

    let tar = listing(&output, &["tar", "--zstd", "-tvf", "p-1.2.3.tar.zst"]);
    check_installed(&tar);
    assert!(tar.contains("-rwxr-xr-x"), "{tar}");
    let check_owner_and_modes = |listing: &str| {
        for line in listing.lines() {
            assert!(line.contains(" 0/0 "), "{listing}");
            assert!(
                !line.starts_with('d') || line.starts_with("drwxr-xr-x "),
                "{listing}"
            );
        }
    };
    check_owner_and_modes(&tar);
    let extracted = project.dir.join("extracted");
    fs::create_dir(&extracted).unwrap();
    listing(
        &extracted,
        &[
            "tar",
            "--zstd",
            "-xf",
            output.join("p-1.2.3.tar.zst").to_str().unwrap(),
        ],
    );
    assert!(
        Command::new(extracted.join("usr/bin/demo"))
            .status()
            .unwrap()
            .success()
    );

    if in_path("unzip") {
        check_installed(&listing(&output, &["unzip", "-Z1", "p-1.2.3.zip"]));
        let modes = listing(&output, &["unzip", "-Z", "p-1.2.3.zip"]);
        assert!(
            modes
                .lines()
                .any(|line| line.starts_with("-rwxr-xr-x") && line.ends_with("usr/bin/demo")),
            "{modes}"
        );
        assert!(!modes.contains("drwx------"), "{modes}");
    }

    let deb = fs::read(output.join("p_1.2.3_amd64.deb")).unwrap();
    let members = ar_members(&deb);
    assert_eq!(
        members
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["debian-binary", "control.tar.zst", "data.tar.zst"]
    );
    assert_eq!(members[0].1, b"2.0\n");
    fs::write(project.dir.join("control.tar.zst"), &members[1].1).unwrap();
    fs::write(project.dir.join("data.tar.zst"), &members[2].1).unwrap();
    let control = listing(
        &project.dir,
        &["tar", "--zstd", "-xOf", "control.tar.zst", "control"],
    );
    for field in [
        "Package: p\n",
        "Version: 1.2.3\n",
        "Architecture: amd64\n",
        "Maintainer: p <p@localhost>\n",
        "Description: p packaged by easypp\n",
    ] {
        assert!(control.contains(field), "missing {field:?} in {control}");
    }
    let data = listing(&project.dir, &["tar", "--zstd", "-tvf", "data.tar.zst"]);
    check_installed(&data);
    check_owner_and_modes(&data);

    if have("dpkg-deb") {
        let info = listing(&output, &["dpkg-deb", "-I", "p_1.2.3_amd64.deb"]);
        assert!(info.contains("Package: p"), "{info}");
        check_installed(&listing(&output, &["dpkg-deb", "-c", "p_1.2.3_amd64.deb"]));
    }
}

#[test]
fn defaults_to_a_tar_zst_and_honors_prefix_and_output_dir() {
    let project = demo("package-defaults");
    let help = project.ok(&["package", "--help"]);
    for flag in [
        "--format",
        "--output-dir",
        "--prefix",
        "--linkage",
        "--release",
    ] {
        assert!(help.contains(flag), "missing {flag} in {help}");
    }
    project.ok(&["package", "--release"]);
    assert!(project.exists("build/packages/p-1.2.3.tar.zst"));
    assert!(project.exists("build/packages/p-1.2.3.tar.zst.sha256"));
    assert!(!project.exists("build/packages/p-1.2.3.zip"));

    project.ok(&[
        "package",
        "--release",
        "--prefix",
        "/opt/demo",
        "--output-dir",
        "dist",
    ]);
    let tar = listing(
        &project.dir.join("dist"),
        &["tar", "--zstd", "-tf", "p-1.2.3.tar.zst"],
    );
    assert!(
        names(&tar).iter().any(|name| name == "opt/demo/bin/demo"),
        "{tar}"
    );

    let rejected = project.fails(&["package", "--release", "--format", "rpm"]);
    assert!(rejected.contains("rpm"), "{rejected}");
    let rejected = project.fails(&["package", "--release", "--prefix", "usr"]);
    assert!(
        rejected.contains("--prefix must be an absolute path"),
        "{rejected}"
    );
}

fn package(project: &Project, args: &[&str]) -> Command {
    let mut command = Command::new(easypp());
    command.arg("package").args(args).current_dir(&project.dir);
    command
}

fn archive_names(archive: &Path) -> Vec<String> {
    let name = archive.file_name().unwrap().to_string_lossy();
    listing(archive.parent().unwrap(), &["tar", "-tzf", &name])
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn source_recipes_contain_only_project_files() {
    if !have("git") {
        return;
    }
    let project = demo("recipe-sources");
    project
        .write(".env", "TOKEN=secret\n")
        .write(".gitignore", "notes.txt\n")
        .write("notes.txt", "private\n")
        .write("build/leftover.txt", "old\n")
        .write("src/thirdparty/.easypp/tiny/tiny.h", "#define TINY 1\n");
    listing(&project.dir, &["git", "init", "-q"]);
    let args = ["--format", "easybuild", "--format", "spack"];
    let out = package(&project, &args).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));

    let easybuild = project.dir.join("build/packages/easybuild");
    let repo = project.dir.join("build/packages/spack/spack_repo/easypp_p");
    let archive = easybuild.join("p-1.2.3.tar.gz");
    let names = archive_names(&archive);
    for expected in [
        "p-1.2.3/CMakeLists.txt",
        "p-1.2.3/cmake/EasyppInstall.cmake",
        "p-1.2.3/src/bin/demo.cpp",
        "p-1.2.3/src/thirdparty/.easypp/tiny/tiny.h",
    ] {
        assert!(names.iter().any(|name| name == expected), "{names:?}");
    }
    for private in [".env", ".git", "notes.txt", "build/"] {
        assert!(
            !names.iter().any(|name| name.contains(private)),
            "{names:?}"
        );
    }
    // The export exists only in the archive.
    assert!(!project.dir.join("CMakeLists.txt").exists());

    let sum = listing(&easybuild, &["sha256sum", "p-1.2.3.tar.gz"]);
    let digest = sum.split_whitespace().next().unwrap();
    let easyconfig = fs::read_to_string(easybuild.join("p-1.2.3.eb")).unwrap();
    let spack = fs::read_to_string(repo.join("packages/p/package.py")).unwrap();
    for recipe in [&easyconfig, &spack] {
        assert!(recipe.contains(digest), "{recipe}");
    }
    assert!(
        easyconfig.contains("'files': [\"bin/demo\"]"),
        "{easyconfig}"
    );
    assert!(spack.contains("class P(CMakePackage):"), "{spack}");
    assert!(
        fs::read_to_string(repo.join("repo.yaml"))
            .unwrap()
            .contains("namespace: easypp_p\n")
    );

    // The checksum in a published recipe must survive another run.
    let out = package(&project, &args).output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        fs::read_to_string(easybuild.join("p-1.2.3.eb")).unwrap(),
        easyconfig
    );

    let out = package(&project, &["--format", "spack", "--format", "zip"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    std::os::unix::fs::symlink("/etc/hosts", project.dir.join("src/bin/hosts.txt")).unwrap();
    let out = package(&project, &["--format", "spack"]).output().unwrap();
    assert!(!out.status.success());
    assert!(
        text(&out).contains("links outside the project"),
        "{}",
        text(&out)
    );
}

/// Installed packages identify themselves, so the recipes need no table of
/// names. Each fixture prefix holds the record its package manager writes.
#[test]
fn recipes_name_the_packages_that_supplied_the_headers() {
    if !have("pkg-config") {
        return;
    }
    let project = Project::temporary("recipe-dependencies");
    let library = |prefix: &str, name: &str| {
        let prefix = project.dir.join(prefix);
        project
            .write(
                &format!("{}/include/{name}.h", prefix.display()),
                &format!("#define {} 1\n", name.to_uppercase()),
            )
            .write(
                &format!("{}/lib/pkgconfig/{name}.pc", prefix.display()),
                &format!(
                    "Name: {name}\nDescription: fixture\nVersion: 1\nCflags: -I{}/include\n",
                    prefix.display()
                ),
            );
        prefix
    };
    let compiler = project.dir.join("sw/software/GCC/13.2.0");
    let grid = library("sw/software/Grid/2.1-GCC-13.2.0-MPI", "grid");
    let mesh = library("spack/mesh-3.4-abcdef", "mesh");
    let loose = library("loose", "loose");
    project
        .write(
            "sw/software/GCC/13.2.0/easybuild/GCC-13.2.0.eb",
            "name = 'GCC'\nversion = '13.2.0'\ntoolchain = SYSTEM\nmoduleclass = 'compiler'\n",
        )
        .write(
            "sw/software/Grid/2.1-GCC-13.2.0-MPI/easybuild/Grid-2.1-GCC-13.2.0-MPI.eb",
            "name = 'Grid'\nversion = '2.1'\nversionsuffix = '-MPI'\n\
             toolchain = {'name': 'GCC', 'version': '13.2.0'}\nmoduleclass = 'lib'\n",
        )
        .write(
            "sw/software/CMake/3.27.6-GCC-13.2.0/easybuild/CMake-3.27.6-GCC-13.2.0.eb",
            "name = 'CMake'\nversion = '3.27.6'\n\
             toolchain = {'name': 'GCC', 'version': '13.2.0'}\nmoduleclass = 'devel'\n",
        )
        .write(
            "spack/mesh-3.4-abcdef/.spack/spec.json",
            r#"{"spec": {"nodes": [{"name": "mesh", "version": "3.4"}, {"name": "zlib", "version": "1"}]}}"#,
        )
        .write(
            "spack.lock.d/spack.lock",
            r#"{"roots": [{"hash": "abcdef", "spec": "mesh@3+parallel"}]}"#,
        )
        .write(
            "src/bin/app.c",
            "#include <grid.h>\n#include <loose.h>\n#include <mesh.h>\nint main(void) { return GRID + MESH + LOOSE != 3; }\n",
        );
    let paths = [&grid, &mesh, &loose].map(|prefix| prefix.join("lib/pkgconfig"));
    let out = package(&project, &["--format", "easybuild", "--format", "spack"])
        .env("PKG_CONFIG_PATH", std::env::join_paths(&paths).unwrap())
        .env("SPACK_ENV", project.dir.join("spack.lock.d"))
        .env("EBROOTGCC", &compiler)
        .env("EBROOTGRID", &grid)
        .output()
        .unwrap();
    let messages = text(&out);
    assert!(out.status.success(), "{messages}");
    let packages = project.dir.join("build/packages");
    let easyconfig = fs::read_to_string(packages.join("easybuild/p-0-GCC-13.2.0.eb")).unwrap();
    for expected in [
        "toolchain = {'name': \"GCC\", 'version': \"13.2.0\"}",
        "builddependencies = [\n    (\"CMake\", \"3.27.6\", \"\", (\"GCC\", \"13.2.0\")),\n]",
        "\ndependencies = [\n    (\"Grid\", \"2.1\", \"-MPI\", (\"GCC\", \"13.2.0\")),\n]",
        "#   loose, found in ",
        "#   mesh, found in ",
    ] {
        assert!(easyconfig.contains(expected), "{expected}\n{easyconfig}");
    }
    let spack =
        fs::read_to_string(packages.join("spack/spack_repo/easypp_p/packages/p/package.py"))
            .unwrap();
    for expected in [
        "depends_on(\"mesh@3+parallel\")  # used here: 3.4\n",
        "depends_on(\"pkgconfig\", type=\"build\")\n",
        "#   grid, found in ",
        "#   loose, found in ",
    ] {
        assert!(spack.contains(expected), "{expected}\n{spack}");
    }
    assert!(
        messages.contains("Spack did not install these requirements"),
        "{messages}"
    );
}

/// Packages of switched-off code would become requirements for everybody who
/// installs the recipe or configures the exported CMake project.
#[test]
fn exports_leave_out_packages_of_switched_off_code() {
    if !have("pkg-config") {
        return;
    }
    let project = Project::temporary("inactive-packages");
    let sdk = project.dir.join("sdk");
    for name in ["mesh", "render"] {
        project
            .write(&format!("sdk/include/{name}/{name}.h"), "#pragma once\n")
            .write(
                &format!("sdk/lib/pkgconfig/{name}.pc"),
                &format!(
                    "Name: {name}\nDescription: fixture\nVersion: 1\nCflags: -I{}/include/{name}\n",
                    sdk.display()
                ),
            );
    }
    project
        .write(
            "src/libs/core/core.c",
            "#ifdef USE_RENDER\n#include \"draw.h\"\n#endif\n#ifdef USE_MESH\n#include <mesh.h>\n#endif\nint core(void) { return 0; }\n",
        )
        .write("src/libs/core/draw.h", "#include <render.h>\n")
        .write("src/libs/core/core.h", "int core(void);\n")
        .write(
            "src/bin/app.c",
            "#include \"core/core.h\"\nint main(void) { return core(); }\n",
        );
    let export = |config: &str| {
        project.write("easypp.conf", config);
        let out = Command::new(easypp())
            .args(["export-cmake", "--force"])
            .current_dir(&project.dir)
            .env("PKG_CONFIG_PATH", sdk.join("lib/pkgconfig"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        let cmake = fs::read_to_string(project.dir.join("CMakeLists.txt")).unwrap();
        ["mesh", "render"].map(|name| cmake.contains(name))
    };
    let rule = |flag: &str| format!("[[compile]]\npath = 'src/libs/core'\nflags = ['{flag}']\n");
    assert_eq!(export(""), [false, false]);
    assert_eq!(export(&rule("-DUSE_MESH")), [true, false]);
    assert_eq!(export(&rule("-DUSE_RENDER")), [false, true]);
}

/// Open MPI repeats `-Wl,-rpath -Wl,DIR` for every folder. CMake and pkgconf 3
/// remove repeated options, which would leave DIR as an input file.
#[test]
fn repeated_linker_option_pairs_survive_pkgconf_and_cmake() {
    if !have("cmake") || !have("pkg-config") {
        return;
    }
    let project = Project::temporary("linker-pairs");
    let sdk = project.dir.join("sdk");
    project
        .write("sdk/include/pairs.h", "int pairs(void);\n")
        .write("sdk/one/keep", "")
        .write("sdk/two/keep", "")
        .write(
            "sdk/pc/pairs.pc",
            &format!(
                "Name: pairs\nDescription: fixture\nVersion: 1\nCflags: -I{0}/include\n\
                 Libs: -Wl,-rpath -Wl,{0}/one -Wl,-rpath -Wl,{0}/two\n",
                sdk.display()
            ),
        )
        .write("src/libs/user/user.h", "int user(void);\n")
        .write(
            "src/libs/user/user.c",
            "#include <pairs.h>\nint user(void) { return 0; }\n",
        )
        .write(
            "src/bin/app.c",
            "#include \"user/user.h\"\nint main(void) { return user(); }\n",
        );
    for args in [
        &[easypp(), "build"][..],
        &[easypp(), "export-cmake"],
        &[
            "cmake",
            "-S.",
            "-Bbuild-cmake",
            "-DCMAKE_INSTALL_PREFIX=out",
        ],
        &["cmake", "--build", "build-cmake"],
        &["cmake", "--install", "build-cmake", "--prefix", "out"],
    ] {
        let out = Command::new(args[0])
            .args(&args[1..])
            .current_dir(&project.dir)
            .env("PKG_CONFIG_PATH", sdk.join("pc"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", text(&out));
    }
    for program in ["build/debug/bin/app", "build-cmake/app"] {
        let dynamic = listing(&project.dir, &["readelf", "--dynamic", program]);
        for folder in ["one", "two"] {
            let folder = sdk.join(folder);
            assert!(dynamic.contains(folder.to_str().unwrap()), "{dynamic}");
        }
    }
}
