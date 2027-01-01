//! Qt programs for Windows, built with a small stand-in for a shared MXE SDK.
use super::support::*;
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;

const SHARED: &str = "x86_64-w64-mingw32.shared";

/// Real PE files, so the installation follows real imports.
const SDK: &str = r#"
set -e
sdk=sdk/usr/x86_64-w64-mingw32.shared
qt=$sdk/qt6
mkdir -p sdk/usr/bin sdk/usr/host/libexec $sdk/bin $sdk/lib $sdk/include \
    $qt/bin $qt/lib/pkgconfig $qt/include/QtCore $qt/include/QtGui \
    $qt/plugins/platforms $qt/plugins/imageformats $qt/plugins/tls
dll() {
    output=$1 implib=$2 body=$3
    shift 3
    printf 'int DllMainCRTStartup(void *a, unsigned b, void *c) { return 1; }\n%s\n' "$body" > part.c
    clang --target=x86_64-w64-mingw32 -nostdlib -fuse-ld=lld -shared part.c "$@" \
        -o "$output" -Wl,--out-implib,"$implib"
}
export='__declspec(dllexport) int'
import='__declspec(dllimport) int'
dll user32.dll $sdk/lib/libuser32.a "$export system_call(void) { return 0; }"
dll $sdk/bin/Support.dll $sdk/lib/libSupport.dll.a "$export support(void) { return 0; }"
dll $qt/bin/Qt6Core.dll $qt/lib/libQt6Core.dll.a \
    "$import system_call(void); $export core(void) { return system_call(); }" $sdk/lib/libuser32.a
dll $qt/bin/Qt6Gui.dll $qt/lib/libQt6Gui.dll.a \
    "$import core(void); $export gui(void) { return core(); }" $qt/lib/libQt6Core.dll.a
dll $qt/bin/Qt6Pdf.dll $qt/lib/libQt6Pdf.dll.a "$export pdf(void) { return 0; }"
dll $qt/plugins/platforms/qwindows.dll unused.a \
    "$import gui(void); $import support(void); $export plugin(void) { return gui() + support(); }" \
    $qt/lib/libQt6Gui.dll.a $sdk/lib/libSupport.dll.a
dll $qt/plugins/platforms/qoffscreen.dll unused.a "$export plugin(void) { return 0; }"
dll $qt/plugins/imageformats/qgif.dll unused.a "$export plugin(void) { return 0; }"
dll $qt/plugins/imageformats/qpdf.dll unused.a \
    "$import pdf(void); $export plugin(void) { return pdf(); }" $qt/lib/libQt6Pdf.dll.a
dll $qt/plugins/tls/qschannelbackend.dll unused.a "$export plugin(void) { return 0; }"
rm user32.dll part.c unused.a

echo '#define Q_OBJECT int meta();
class QObject {};' > $qt/include/QtCore/QObject
echo '#include <QtCore/QObject>
extern "C" __declspec(dllimport) int gui(void);' > $qt/include/QtGui/QWindow
module() {
    printf 'prefix=${pcfiledir}/../..\nName: Qt6%s\nDescription: fixture\nVersion: 6.12.1\n' "$1"
    printf 'Cflags: -I${prefix}/include/Qt%s -I${prefix}/include\n' "$1"
    printf 'Libs: -L${prefix}/lib -lQt6%s -nostdlib -fuse-ld=lld -Wl,--entry,entry\n' "$1"
}
module Core > $qt/lib/pkgconfig/Qt6Core.pc
{ module Gui; echo 'Requires: Qt6Core'; } > $qt/lib/pkgconfig/Qt6Gui.pc
"#;

const MOC: &str = r#"#!/bin/sh
while [ $# -gt 0 ]; do
    case $1 in
    -o) output=$2; shift ;;
    --dep-file-path) depfile=$2; shift ;;
    esac
    shift
done
echo 'int moc_of_the_sdk() { return 0; }' > "$output"
echo "$output:" > "$depfile"
"#;

fn script(p: &Project, path: &str, text: &str) {
    p.write(path, text);
    fs::set_permissions(p.dir.join(path), fs::Permissions::from_mode(0o755)).unwrap();
}

fn project(name: &str) -> Project {
    let p = Project::temporary(name);
    p.write(
        "src/bin/viewer/window.h",
        "#pragma once\n#include <QtGui/QWindow>\nclass Window : public QObject {\n    Q_OBJECT\n};\n",
    )
    .write(
        "src/bin/viewer/main.cpp",
        "#include \"window.h\"\nint moc_of_the_sdk();\nextern \"C\" int entry() { return gui() + moc_of_the_sdk(); }\n",
    );
    p
}

/// The host's own moc comes first on PATH and must stay unused.
fn easypp_for(p: &Project, target: &str, args: &[&str]) -> Output {
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    Command::new(easypp())
        .args(args)
        .args(["--target", target])
        .current_dir(&p.dir)
        .env("PATH", path)
        .env("MXE_ROOT", p.dir.join("sdk"))
        .env("DESTDIR", p.dir.join("package"))
        .output()
        .unwrap()
}

fn installed(p: &Project) -> BTreeSet<String> {
    fn walk(dir: &Path, root: &Path, files: &mut BTreeSet<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, files);
            } else {
                files.insert(path.strip_prefix(root).unwrap().display().to_string());
            }
        }
    }
    let root = p.dir.join("package/usr/bin");
    let mut files = BTreeSet::new();
    walk(&root, &root, &mut files);
    files
}

#[test]
fn shared_mxe_builds_and_installs_qt_programs() {
    if !["clang", "clang++", "ld.lld", "llvm-ar", "pkg-config"]
        .into_iter()
        .all(have)
    {
        return;
    }
    let p = project("mxe-qt");
    let made = Command::new("bash")
        .args(["-c", SDK])
        .current_dir(&p.dir)
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", text(&made));
    for (name, body) in [
        ("gcc", "exec clang --target=x86_64-w64-mingw32 \"$@\""),
        ("g++", "exec clang++ --target=x86_64-w64-mingw32 \"$@\""),
        (
            "pkg-config",
            "sdk=$MXE_ROOT/usr/x86_64-w64-mingw32.shared\n\
             PKG_CONFIG_PATH=$sdk/qt6/lib/pkgconfig PKG_CONFIG_LIBDIR=$sdk/lib/pkgconfig exec pkg-config \"$@\"",
        ),
    ] {
        script(
            &p,
            &format!("sdk/usr/bin/{SHARED}-{name}"),
            &format!("#!/bin/sh\n{body}\n"),
        );
    }
    script(
        &p,
        &format!("sdk/usr/{SHARED}/qt6/bin/qmake"),
        "#!/bin/sh\n/moved/mxe/qmake6 \"$@\"\n",
    );
    script(&p, "tools/moc", "#!/bin/sh\necho 'host moc' >&2\nexit 1\n");

    // The packages are installed, so do not ask for them.
    let out = easypp_for(&p, SHARED, &["build"]);
    assert!(
        !out.status.success()
            && text(&out).contains("/moved/mxe/qmake6")
            && text(&out).contains("if its folder was moved")
            && !text(&out).contains("install MXE packages"),
        "{}",
        text(&out)
    );
    script(
        &p,
        &format!("sdk/usr/{SHARED}/qt6/bin/qmake"),
        "#!/bin/sh\ncase \"$1 $2\" in\n\
         '-query QT_HOST_LIBEXECS') echo \"$MXE_ROOT/usr/host/libexec\" ;;\n\
         '-query QT_HOST_BINS') echo \"$MXE_ROOT/usr/host/bin\" ;;\n\
         *) exit 1 ;;\nesac\n",
    );

    // The tools of the build machine can belong to another Qt release.
    let out = easypp_for(&p, SHARED, &["build"]);
    assert!(!out.status.success());
    assert!(
        text(&out).contains("needs moc from the Qt 6 packages")
            && text(&out).contains("qt6-qtbase"),
        "{}",
        text(&out)
    );

    script(&p, "sdk/usr/host/libexec/moc", MOC);
    let out = easypp_for(&p, SHARED, &["install", "--prefix", "/usr"]);
    assert!(out.status.success(), "{}", text(&out));
    // user32.dll comes with Windows, and nothing here uses Qt PDF or Network.
    assert_eq!(
        installed(&p),
        [
            "Qt6Core.dll",
            "Qt6Gui.dll",
            "Support.dll",
            "imageformats/qgif.dll",
            "platforms/qwindows.dll",
            "viewer.exe",
        ]
        .map(String::from)
        .into()
    );
    assert!(!text(&out).contains("warning"), "{}", text(&out));

    fs::remove_file(p.dir.join(format!(
        "sdk/usr/{SHARED}/qt6/plugins/platforms/qwindows.dll"
    )))
    .unwrap();
    let out = easypp_for(&p, SHARED, &["install", "--prefix", "/usr", "--override"]);
    assert!(
        !out.status.success() && text(&out).contains("platforms/qwindows.dll, which is missing"),
        "{}",
        text(&out)
    );
}

#[test]
fn lint_for_mxe_warns_about_the_cpp_sources_it_skips() {
    if !have("clang-tidy") {
        return;
    }
    let p = Project::temporary("mxe-lint");
    for name in ["gcc", "g++", "pkg-config"] {
        script(
            &p,
            &format!("sdk/usr/bin/{SHARED}-{name}"),
            "#!/bin/sh\nexit 1\n",
        );
    }
    fs::create_dir_all(p.dir.join("sdk/usr").join(SHARED)).unwrap();
    p.write(
        "src/bin/viewer/main.cpp",
        "#include <type_traits>\nint main() { return std::is_same_v<int, char>; }\n",
    )
    .write("src/bin/tool/main.c", "int main(void) { return 0; }\n");
    let out = easypp_for(&p, SHARED, &["lint"]);
    let report = text(&out);
    assert!(
        out.status.success()
            && report.contains("Skipped 1 C++ file(s)")
            && report.contains("Linting src/bin/tool/main.c")
            && !report.contains("Linting src/bin/viewer/main.cpp"),
        "{report}"
    );

    // The C sources are still checked.
    p.write(
        "src/bin/tool/main.c",
        "int main(void) { return missing; }\n",
    );
    let out = easypp_for(&p, SHARED, &["lint"]);
    assert!(
        !out.status.success() && text(&out).contains("clang-tidy failed for src/bin/tool/main.c"),
        "{}",
        text(&out)
    );
}

#[test]
fn qt_for_other_cross_targets_names_the_supported_one() {
    if !["clang", "clang++"].into_iter().all(have) {
        return;
    }
    let p = project("mxe-qt-static");
    let target = "x86_64-w64-mingw32.static";
    for name in ["gcc", "g++", "pkg-config"] {
        script(
            &p,
            &format!("sdk/usr/bin/{target}-{name}"),
            "#!/bin/sh\nexit 1\n",
        );
    }
    fs::create_dir_all(p.dir.join("sdk/usr").join(target)).unwrap();
    // Resources need Qt even when no source includes it.
    p.write(
        "src/libs/art/art.qrc",
        "<RCC><qresource><file>art.txt</file></qresource></RCC>\n",
    )
    .write("src/libs/art/art.txt", "art\n")
    .write("src/libs/art/art.cpp", "int art() { return 0; }\n");
    for (target, message) in [
        (target, "Use x86_64-w64-mingw32.shared."),
        ("x86_64-linux-musl", "only MXE's shared ones"),
    ] {
        let out = easypp_for(&p, target, &["build"]);
        assert!(
            !out.status.success() && text(&out).contains(message),
            "{}",
            text(&out)
        );
    }

    fs::remove_dir_all(p.dir.join("src/libs")).unwrap();
    p.write(
        "src/bin/viewer/main.cpp",
        "#include \"wsdl_quote.h\"\nint main() {}\n",
    )
    .write("src/bin/viewer/quote.wsdl", "<definitions/>\n");
    let out = easypp_for(&p, target, &["build"]);
    assert!(
        !out.status.success() && text(&out).contains("KD SOAP code generation"),
        "{}",
        text(&out)
    );
}
