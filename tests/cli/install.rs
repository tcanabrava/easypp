use super::support::*;
use std::os::unix::fs::symlink;

#[test]
fn stages_a_runnable_package_without_installing_into_home() {
    let project = Project::temporary("stage-package");
    project
        .write("src/libs/answer/answer.hpp", "int answer();\n")
        .write(
            "src/libs/answer/answer.cpp",
            "int answer() { return 42; }\n",
        )
        .write(
            "src/bin/demo.cpp",
            "#include \"answer/answer.hpp\"\nint main() { return answer() != 42; }\n",
        )
        .write("data/demo.desktop", "[Desktop Entry]\nName=Demo\n");
    let home = project.dir.join("home");
    let stage = project.dir.join("package root");
    let mut command = Command::new(easypp());
    command
        .current_dir(&project.dir)
        .env("HOME", &home)
        .env("DESTDIR", &stage)
        .args([
            "install",
            "--release",
            "--linkage",
            "shared",
            "--prefix",
            "/usr",
        ]);
    let output = command.output().unwrap();
    assert!(output.status.success(), "{}", text(&output));
    let prefix = stage.join("usr");
    let program = prefix.join("bin/demo");
    assert!(Command::new(program).status().unwrap().success());
    assert!(prefix.join("lib/libanswer.so").is_file());
    assert!(prefix.join("share/applications/demo.desktop").is_file());
    let entries: Vec<_> = fs::read_dir(&prefix).unwrap().collect();
    assert_eq!(entries.len(), 3, "{entries:?}");
    assert!(!home.join("easypp").exists());
    assert!(!stage.join("usr/local").exists());

    let collision = command.output().unwrap();
    assert!(!collision.status.success());
    assert!(
        text(&collision).contains("pass --override"),
        "{}",
        text(&collision)
    );
    project.write("data/demo.desktop", "[Desktop Entry]\nName=Updated\n");
    let updated = command.arg("--override").output().unwrap();
    assert!(updated.status.success(), "{}", text(&updated));
    assert_eq!(
        fs::read_to_string(prefix.join("share/applications/demo.desktop")).unwrap(),
        "[Desktop Entry]\nName=Updated\n"
    );
}

#[test]
fn an_explicit_prefix_supports_managed_uninstall() {
    let project = Project::temporary("install-prefix");
    project.write("src/bin/demo.cpp", "int main() { return 0; }\n");
    let prefix = project.dir.join("prefix");
    let mut command = Command::new(easypp());
    command.current_dir(&project.dir).env_remove("DESTDIR");
    let installed = command
        .args(["install", "--release", "--prefix"])
        .arg(&prefix)
        .output()
        .unwrap();
    assert!(installed.status.success(), "{}", text(&installed));
    assert!(prefix.join("bin/demo").exists());

    let uninstall = || {
        let mut command = Command::new(easypp());
        command
            .current_dir(&project.dir)
            .env_remove("DESTDIR")
            .env("PATH", "")
            .args(["uninstall", "--prefix"])
            .arg(&prefix);
        command
    };
    let rejected = uninstall()
        .env("DESTDIR", project.dir.join("staging"))
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(text(&rejected).contains("DESTDIR"), "{}", text(&rejected));
    let rejected = uninstall()
        .args(["--target", easypp_core::cross::TRIPLE])
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(
        text(&rejected).contains("staged ARM64"),
        "{}",
        text(&rejected)
    );
    assert!(prefix.join("bin/demo").exists());

    let removed = uninstall().output().unwrap();
    assert!(removed.status.success(), "{}", text(&removed));
    assert!(!prefix.join("bin/demo").exists());
}

#[test]
fn rejects_staging_destinations_that_escape_the_root() {
    let project = Project::temporary("stage-paths");
    project.write("src/bin/demo.cpp", "int main() { return 0; }\n");
    let stage = project.dir.join("stage");
    let outside = project.dir.join("outside");
    fs::create_dir(&stage).unwrap();
    fs::create_dir(&outside).unwrap();
    symlink(&outside, stage.join("usr")).unwrap();
    let command = |prefix| {
        Command::new(easypp())
            .current_dir(&project.dir)
            .env("DESTDIR", &stage)
            .args(["install", "--prefix", prefix])
            .output()
            .unwrap()
    };
    let traversal = command("/usr/../outside");
    assert!(!traversal.status.success());
    assert!(text(&traversal).contains("--prefix must be an absolute path"));
    let redirected = command("/usr/local");
    assert!(!redirected.status.success());
    assert!(text(&redirected).contains("cannot recover installation"));

    let linked_root = project.dir.join("linked-root");
    symlink(&outside, &linked_root).unwrap();
    let redirected_root = Command::new(easypp())
        .current_dir(&project.dir)
        .env("DESTDIR", linked_root.join("."))
        .args(["install", "--prefix", "/usr"])
        .output()
        .unwrap();
    assert!(!redirected_root.status.success());
    assert!(text(&redirected_root).contains("cannot recover installation"));
    assert!(!project.exists("build"));
    assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
}
