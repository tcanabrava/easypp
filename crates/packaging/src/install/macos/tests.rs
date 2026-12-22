use super::*;
use easypp_core::process::in_path;
use std::ffi::OsStr;

#[test]
fn relocates_transitive_sdk_imports_without_changing_originals() {
    if !["clang", "ld64.lld", "llvm-install-name-tool"]
        .into_iter()
        .all(in_path)
    {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let sdk = root.join("original SDK");
    fs::create_dir(&sdk).unwrap();
    let nested = sdk.join("nested");
    fs::create_dir(&nested).unwrap();
    let leaf = nested.join("libleaf.1.dylib");
    let base = sdk.join("libbase.dylib");
    let api = sdk.join("libapi.dylib");
    let exe = root.join("client");
    let compile = |code: &str, output: &Path, args: &[&str], paths: &[&Path]| {
        fs::write(root.join("input.c"), code).unwrap();
        let out = Command::new("clang")
            .current_dir(root)
            .args([
                "--target=arm64-apple-macos11",
                "-nostdlib",
                "-fuse-ld=lld",
                "-Wl,-headerpad_max_install_names",
                "-Wl,-undefined,dynamic_lookup",
                "input.c",
            ])
            .args(args)
            .args(paths)
            .arg("-o")
            .arg(output)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    compile(
        "int base(void){return 40;}",
        &base,
        &["-dynamiclib", "-Wl,-install_name,@rpath/libbase.dylib"],
        &[],
    );
    compile(
        "int base(void); int leaf(void){return base()+1;}",
        &leaf,
        &["-dynamiclib", "-Xlinker", "-install_name", "-Xlinker"],
        &[&leaf, &base],
    );
    compile(
        "int leaf(void); int api(void){return leaf()+1;}",
        &api,
        &["-dynamiclib", "-Wl,-install_name,@rpath/libapi.2.dylib"],
        &[&leaf],
    );
    compile(
        "int api(void); int start(void){return api();}",
        &exe,
        &["-Wl,-e,_start", "-Xlinker", "-rpath", "-Xlinker"],
        &[&sdk, &api],
    );
    let original = [&exe, &api, &leaf].map(|p| fs::read(p).unwrap());
    let mut files = BTreeMap::from([(PathBuf::from("bin/client"), exe.clone())]);
    let mut conflict = files.clone();
    conflict.insert(PathBuf::from("lib/libleaf.1.dylib"), api.clone());
    let error = prepare(&mut conflict, &BTreeMap::new(), root).unwrap_err();
    assert!(error.contains("would both install"), "{error}");

    // Both clients use the same API and leaf, but the leaf's @rpath
    // resolves to a different libbase for the second client.
    let other_sdk = root.join("other SDK");
    fs::create_dir(&other_sdk).unwrap();
    compile(
        "int base(void){return 90;}",
        &other_sdk.join("libbase.dylib"),
        &["-dynamiclib", "-Wl,-install_name,@rpath/libbase.dylib"],
        &[],
    );
    let other = root.join("other");
    compile(
        "int api(void); int start(void){return api();}",
        &other,
        &["-Wl,-e,_start", "-rpath"],
        &[&other_sdk, Path::new("-rpath"), &sdk, &api],
    );
    let mut clients = files.clone();
    clients.insert(PathBuf::from("bin/other"), other);
    let error = prepare(&mut clients, &BTreeMap::new(), root).unwrap_err();
    assert!(
        error.contains("would both install as lib/libbase.dylib"),
        "{error}"
    );

    // Without recorded run paths, each client's own -L order must win.
    let mut clients = BTreeMap::new();
    let mut search = BTreeMap::new();
    for (name, first, second) in [("one", &sdk, &other_sdk), ("two", &other_sdk, &sdk)] {
        let client = root.join(name);
        let flags = [
            format!("-L{}", first.display()),
            format!("-L{}", second.display()),
        ];
        compile(
            "int base(void); int start(void){return base();}",
            &client,
            &["-Wl,-e,_start", &flags[0], &flags[1], "-lbase"],
            &[],
        );
        search.insert(client.clone(), search_dirs(&[], &flags));
        clients.insert(Path::new("bin").join(name), client);
    }
    let error = prepare(&mut clients.clone(), &search, root).unwrap_err();
    assert!(
        error.contains("would both install as lib/libbase.dylib"),
        "{error}"
    );
    // Both clients now agree. A cycle through the shared SDK should
    // terminate and result in exactly one relocated copy of each dylib.
    search.insert(root.join("two"), search[&root.join("one")].clone());
    let original_base = fs::read(&base).unwrap();
    compile(
        "int api(void); int base(void){return api();}",
        &base,
        &["-dynamiclib", "-Wl,-install_name,@rpath/libbase.dylib"],
        &[&api],
    );
    let relocated = prepare(&mut clients, &search, root).unwrap();
    assert_eq!(clients.len(), 5);
    assert_eq!(
        MachOPaths::read(&clients[Path::new("lib/libbase.dylib")])
            .unwrap()
            .imports,
        [Path::new("@loader_path/libapi.2.dylib")]
    );
    drop(relocated);
    fs::write(&base, &original_base).unwrap();

    // The recorded run path wins over a conflicting linker fallback.
    let fallback = BTreeMap::from([(exe.clone(), vec![other_sdk])]);
    let scratch = prepare(&mut files, &fallback, root).unwrap();
    assert_eq!(
        fs::read(&files[Path::new("lib/libbase.dylib")]).unwrap(),
        original_base
    );
    assert_eq!([&exe, &api, &leaf].map(|p| fs::read(p).unwrap()), original);
    let installed = root.join("installed");
    for (dest, source) in &files {
        let output = installed.join(dest);
        fs::create_dir_all(output.parent().unwrap()).unwrap();
        fs::copy(source, output).unwrap();
    }
    drop(scratch);
    fs::rename(&sdk, root.join("offline")).unwrap();
    let moved = root.join("moved folder");
    fs::rename(installed, &moved).unwrap();
    let inspect = |dest: &str| MachOPaths::read(&moved.join(dest)).unwrap();
    let client = inspect("bin/client");
    assert_eq!(
        client.imports,
        [Path::new("@loader_path/../lib/libapi.2.dylib")]
    );
    assert!(client.rpaths.is_empty());
    assert_eq!(
        inspect("lib/libapi.2.dylib").imports,
        [Path::new("@loader_path/libleaf.1.dylib")]
    );
    assert_eq!(
        inspect("lib/libleaf.1.dylib").ids,
        [Path::new("@rpath/libleaf.1.dylib")]
    );
    assert_eq!(
        inspect("lib/libleaf.1.dylib").imports,
        [Path::new("@loader_path/libbase.dylib")]
    );
    assert_eq!(
        inspect("lib/libbase.dylib").ids,
        [Path::new("@rpath/libbase.dylib")]
    );
}

#[test]
fn a_shared_dylib_cannot_bundle_an_import_another_caller_cannot_find() {
    if !["clang", "ld64.lld", "llvm-install-name-tool"]
        .into_iter()
        .all(in_path)
    {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let sdk = root.join("sdk");
    let base_dir = root.join("base");
    fs::create_dir(&sdk).unwrap();
    fs::create_dir(&base_dir).unwrap();
    let compile = |code: &str, output: &Path, args: &[&OsStr]| {
        fs::write(root.join("input.c"), code).unwrap();
        let out = Command::new("clang")
            .current_dir(root)
            .args([
                "--target=arm64-apple-macos11",
                "-nostdlib",
                "-fuse-ld=lld",
                "-Wl,-undefined,dynamic_lookup",
                "input.c",
            ])
            .args(args)
            .arg("-o")
            .arg(output)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let base = base_dir.join("libbase.dylib");
    let api = sdk.join("libapi.dylib");
    compile(
        "int base(void){return 41;}",
        &base,
        &["-dynamiclib", "-Wl,-install_name,@rpath/libbase.dylib"].map(OsStr::new),
    );
    compile(
        "int base(void); int api(void){return base()+1;}",
        &api,
        &[
            OsStr::new("-dynamiclib"),
            OsStr::new("-Wl,-install_name,@rpath/libapi.dylib"),
            base.as_os_str(),
        ],
    );
    // Only the first client's run paths locate libbase. Bundling it would
    // also change what the second client loads through the shared libapi.
    let mut files = BTreeMap::new();
    for (name, rpaths) in [("one", &[&sdk, &base_dir][..]), ("two", &[&sdk])] {
        let client = root.join(name);
        let mut args = vec![OsStr::new("-Wl,-e,_start")];
        for rpath in rpaths {
            args.extend([OsStr::new("-rpath"), rpath.as_os_str()]);
        }
        args.push(api.as_os_str());
        compile(
            "int api(void); int start(void){return api();}",
            &client,
            &args,
        );
        files.insert(Path::new("bin").join(name), client);
    }
    let error = prepare(&mut files, &BTreeMap::new(), root).unwrap_err();
    assert!(
        error.contains("@rpath/libbase.dylib") && error.contains("system or missing"),
        "{error}"
    );
}
