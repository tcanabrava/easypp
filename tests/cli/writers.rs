use super::support::*;

#[test]
fn clean_static_preserves_shared_builds_sdks_and_other_environments() {
    let p = Project::new("clean-static");
    p.write("easypp.conf", "[environment.lab]\n")
        .write("build/debug/program", "")
        .write("build/release/program", "")
        .write("build/shared/debug/program", "")
        .write("build/environment/lab/debug/program", "")
        .write("build/environment/lab/shared/release/program", "")
        .write("build/aarch64-linux-gnu/sdk/release/program", "")
        .write("build/deps/manifest", "");
    assert!(p.ok(&["clean", "--help"]).contains("--linkage <LINKAGE>"));
    p.ok(&["--linkage", "static", "clean"]);
    assert!(!p.exists("build/debug") && !p.exists("build/release"));
    assert!(p.exists("build/shared/debug/program"));
    assert!(p.exists("build/environment/lab/debug/program"));
    assert!(p.exists("build/aarch64-linux-gnu/sdk/release/program"));
    assert!(p.exists("build/deps/manifest"));
    p.ok(&["clean", "--environment", "lab", "--linkage", "static"]);
    assert!(!p.exists("build/environment/lab/debug"));
    assert!(p.exists("build/environment/lab/shared/release/program"));
    p.ok(&["clean"]);
    assert!(!p.exists("build"));
}

#[test]
fn clean_never_descends_through_a_linked_build_directory() {
    use std::os::unix::fs::symlink;

    let p = Project::new("clean-link");
    let outside = tempfile::tempdir().unwrap();
    let marker = outside.path().join("shared/keep");
    fs::create_dir(marker.parent().unwrap()).unwrap();
    fs::write(&marker, "keep").unwrap();
    let build = p.dir.join("build");
    symlink(outside.path(), &build).unwrap();
    for linkage in ["static", "shared"] {
        let result = p.run(&["clean", "--linkage", linkage]);
        assert!(marker.exists(), "clean followed the build link");
        assert!(!result.status.success(), "{}", text(&result));
    }
    let clean = ["clean", "--linkage", "shared"];
    fs::remove_file(&build).unwrap();
    p.ok(&clean);
    p.write("build/shared/debug/obj/demo.o", "temporary")
        .write("build/debug/keep", "other profile");
    symlink(outside.path(), build.join("shared/link")).unwrap();
    p.ok(&clean);
    assert!(!p.exists("build/shared"));
    assert!(p.exists("build/debug/keep"));
    assert!(marker.exists());
}

#[test]
fn generator_can_build_a_host_tool_but_cannot_wait_on_its_parent_project() {
    if !have("python3") {
        return;
    }
    let p = Project::temporary("recursive-generator");
    let main = "int main(void) { return 0; }\n";
    p.write("src/bin/demo.c", main)
        .write("tool/src/bin/host.c", main)
        .write(
            "easypp/generate.py",
            r#"import json, subprocess, sys
from pathlib import Path
if sys.argv[1] == "plan":
    print(json.dumps([dict(name="host", component="src/bin/demo.c", outputs=["demo.h"])]))
else:
    subprocess.run([sys.argv[4], "build", "--release"], cwd="tool", check=True, timeout=15)
    subprocess.run([sys.argv[4], "clean"], cwd="src/bin", check=True, timeout=4)
"#,
        );
    let error = p.fails(&["build", "--release"]);
    assert!(p.exists("tool/build/release/bin/host"), "{error}");
    assert!(error.contains("recursive easypp"), "{error}");
    assert!(!error.contains("TimeoutExpired"), "{error}");
    p.ok(&["clean"]);
}

fn waiting_writer(p: &Project, args: &[&str]) -> std::process::Child {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    let mut child = Command::new(easypp())
        .args(args)
        .env_remove("EASYPP_ENVIRONMENT")
        .env_remove("SLURM_JOB_ID")
        .current_dir(p.dir.join("src/bin"))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.as_mut().unwrap());
    let mut message = String::new();
    stderr.read_line(&mut message).unwrap();
    assert!(
        message.contains("for another easypp operation"),
        "{message}"
    );
    child
}

#[test]
fn waiting_build_selects_the_environment_published_under_the_lock() {
    let p = Project::temporary("waiting-environment");
    p.write("src/bin/main.c", "int main(void) { return 0; }\n")
        .write(".env", "SLURM_JOB_ID=123\n");
    let held = fs::File::open(&p.dir).unwrap();
    held.lock().unwrap();
    let build = waiting_writer(&p, &["build", "--release", "--report"]);
    p.write("easypp.conf", "[environment.hpc]\n");
    drop(held);
    let out = build.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(p.exists("build/environment/hpc/release/build-report.json"));
    assert!(!p.exists("build/release/bin/main"));
}

#[test]
fn waiting_run_uses_the_current_slurm_profile_and_releases_the_lock() {
    use std::os::unix::fs::PermissionsExt;

    let p = Project::temporary("waiting-slurm");
    p.write("src/bin/main.c", "int main(void) { return 0; }\n")
        .write(
            ".env",
            &format!(
                "LMOD_CMD=/bin/false\nPATH={}/tools:/usr/bin:/bin\n",
                p.dir.display()
            ),
        )
        .write(
            "tools/salloc",
            "#!/bin/sh\nflock -n ../.. true || exit 1\nprintf '%s\\n' \"$@\" > ../../allocation\n",
        );
    fs::set_permissions(
        p.dir.join("tools/salloc"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let held = fs::File::open(&p.dir).unwrap();
    held.lock().unwrap();
    let run = waiting_writer(&p, &["run", "--release"]);
    p.write("easypp.conf", "[environment.hpc.slurm]\nnodes = 3\n");
    drop(held);
    let out = run.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        fs::read_to_string(p.dir.join("allocation"))
            .unwrap()
            .contains("--nodes=3")
    );
}

#[test]
fn waiting_frozen_build_checks_for_generators_under_the_lock() {
    let p = Project::temporary("waiting-frozen");
    p.write("src/bin/main.c", "int main(void) { return 0; }\n");
    p.ok(&["build", "--release", "--report"]);
    let held = fs::File::open(&p.dir).unwrap();
    held.lock().unwrap();
    let report = "../../build/release/build-report.json";
    let build = waiting_writer(&p, &["build", "--release", "--frozen", report]);
    p.write(
        "easypp/generate.py",
        "raise SystemExit('unexpected generator planning')\n",
    );
    drop(held);
    let out = build.wait_with_output().unwrap();
    assert!(!out.status.success());
    assert!(
        text(&out).contains("--frozen cannot verify projects that use easypp/generate.py"),
        "{}",
        text(&out)
    );
}

#[test]
fn waiting_build_uses_the_current_source_dependency_declaration() {
    let p = Project::temporary("waiting-source");
    p.write("src/bin/main.c", "int main(void) { return 0; }\n")
        .write("../one/include/version.h", "#define VERSION 1\n")
        .write("../two/include/version.h", "#define VERSION 2\n")
        .write("easypp.conf", "[dependencies]\nlib = {path='../one'}\n");
    let held = fs::File::open(&p.dir).unwrap();
    held.lock().unwrap();
    let build = waiting_writer(&p, &["build", "--release"]);
    p.write("easypp.conf", "[dependencies]\nlib = {path='../two'}\n");
    drop(held);
    let out = build.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let header = p.dir.join("src/thirdparty/.easypp/lib/include/version.h");
    assert_eq!(fs::read_to_string(header).unwrap(), "#define VERSION 2\n");
}

#[test]
fn waiting_submission_checks_the_current_source_dependency_declaration() {
    let p = Project::temporary("waiting-submission");
    p.write("src/bin/main.c", "int main(void) { return 0; }\n")
        .write("easypp.conf", "[dependencies]\nold = {path='../old'}\n");
    let held = fs::File::open(&p.dir).unwrap();
    held.lock().unwrap();
    let submit = waiting_writer(
        &p,
        &["jobs", "submit", "--backend", "local", "--no-provision"],
    );
    p.write(
        "easypp.conf",
        "[dependencies]\ncurrent = {path='../current'}\n",
    );
    drop(held);
    let out = submit.wait_with_output().unwrap();
    assert!(!out.status.success());
    assert!(
        text(&out).contains("dependencies.current"),
        "{}",
        text(&out)
    );
    assert!(!p.exists(".easypp-experiments"));
}

#[test]
fn waiting_build_sees_the_first_manifest_published_by_deps_add() {
    let p = Project::temporary("waiting-build");
    p.write("src/bin/main.c", "int main(void) { return 0; }\n");
    let held = fs::File::open(&p.dir).unwrap();
    held.lock().unwrap();
    let build = waiting_writer(&p, &["build", "--release", "--no-provision"]);
    // A concurrent deps add publishes its first recipe for the debug profile.
    p.write("conanfile.txt", "[requires]\nprobe/1.0\n");
    drop(held);
    let out = build.wait_with_output().unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("Conan metadata"), "{}", text(&out));
    assert!(!p.exists("build/release/bin/main"));
}

#[test]
fn clean_waits_for_the_project_writer_lock() {
    let p = Project::new("project-lock");
    p.write("build/debug/marker", "build in progress");
    let held = fs::File::open(&p.dir).unwrap();
    held.lock().unwrap();
    let mut clean = waiting_writer(&p, &["clean"]);
    assert!(p.exists("build/debug/marker"));
    drop(held);
    assert!(clean.wait().unwrap().success());
    assert!(!p.exists("build"));
}

#[test]
fn local_runs_leave_no_staged_binaries_or_spurious_rebuilds() {
    let p = Project::temporary("run-reuse");
    p.write("src/bin/main.c", "int main(void) { return 0; }\n")
        .write(".env", "CPPFLAGS=-I.\n");
    let run = || p.ok(&["run", "--release"]);
    assert!(run().contains("Compiling"));
    let warm = run();
    assert!(
        !warm.contains("Compiling") && !warm.contains("Linking"),
        "{warm}"
    );
    assert_no_runtime_stages(&p);
}

fn assert_no_runtime_stages(p: &Project) {
    assert!(
        fs::read_dir(p.dir.join(".easypp-runtime"))
            .unwrap()
            .all(|entry| entry.unwrap().file_name() == ".gitignore")
    );
}

#[test]
fn interrupted_programs_finish_before_easypp_cleans_up() {
    use rustix::process::{Pid, Signal, kill_process, kill_process_group};
    use std::io::{BufRead, BufReader, Read};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::Stdio;

    let p = Project::temporary("run-interrupt");
    p.write(
        "src/bin/main.c",
        r#"#define _POSIX_C_SOURCE 200809L
#include <signal.h>
#include <stdio.h>
#include <unistd.h>
static volatile sig_atomic_t stop;
static void finish(int signal) { stop = signal; }
int main(int argc, char **argv) {
    (void)argv;
    struct sigaction action = {.sa_handler = finish};
    if (argc > 1) sigaction(SIGINT, &action, NULL);
    puts("ready");
    fflush(stdout);
    for (int i = 0; i < 30 && !stop; i++) sleep(1);
    sleep(1);
    puts("saved");
    return 0;
}
"#,
    );
    p.ok(&["build", "--release"]);
    let start = |args: &[&str]| {
        let mut run = Command::new(easypp())
            .args(["run", "--release"])
            .args(args)
            .current_dir(&p.dir)
            .process_group(0)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = BufReader::new(run.stdout.take().unwrap());
        let mut ready = String::new();
        out.read_line(&mut ready).unwrap();
        assert_eq!(ready, "ready\n");
        (run, out)
    };

    // Ctrl+C reaches both. The program saves its work and ends normally.
    let (mut run, mut out) = start(&["--", "handle"]);
    kill_process_group(Pid::from_child(&run), Signal::INT).unwrap();
    let status = run.wait().unwrap();
    assert!(status.success(), "{status}");
    let mut rest = String::new();
    out.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "saved\n");
    assert_no_runtime_stages(&p);

    // A signal to easypp alone also stops the program, which holds the pipe.
    let (mut run, mut out) = start(&[]);
    kill_process(Pid::from_child(&run), Signal::TERM).unwrap();
    assert_eq!(run.wait().unwrap().signal(), Some(Signal::TERM.as_raw()));
    rest.clear();
    out.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "");
    assert_no_runtime_stages(&p);
}

#[test]
fn stages_of_killed_runs_are_removed_after_a_day() {
    use std::time::{Duration, SystemTime};

    let p = Project::temporary("run-abandoned");
    p.write("src/bin/main.c", "int main(void) { return 0; }\n");
    let stage = |name: &str, days: u64| {
        let path = format!(".easypp-runtime/{name}");
        p.write(&format!("{path}/build/release/bin/main"), "copy");
        let dir = fs::File::open(p.dir.join(path)).unwrap();
        dir.set_modified(SystemTime::now() - Duration::from_secs(days * 86400))
            .unwrap();
        dir
    };
    stage(".tmpkilled", 2);
    stage(".tmprecent", 0);
    stage("mine", 2);
    let running = stage(".tmpactive", 2);
    running.lock_shared().unwrap();
    p.ok(&["run", "--release"]);
    let exists = |name: &str| p.exists(&format!(".easypp-runtime/{name}"));
    assert!(!exists(".tmpkilled"));
    assert!(exists(".tmprecent") && exists("mine") && exists(".tmpactive"));
}

#[test]
fn running_program_can_restart_with_its_shared_library_after_clean() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    let p = Project::temporary("running-clean");
    p.write("src/libs/demo/demo.h", "int value(void);\n")
        .write("src/libs/demo/demo.c", "int value(void) { return 42; }\n")
        .write(
            "src/bin/main.c",
            r#"#include "demo/demo.h"
#include <stdio.h>
#include <unistd.h>
int main(int argc, char **argv) {
    if (argc > 1) return value() != 42;
    puts("started");
    fflush(stdout);
    getchar();
    execl(argv[0], argv[0], "restart", (char *)0);
    return 2;
}
"#,
        );
    let mut run = Command::new(easypp())
        .args(["run", "--release", "--linkage", "shared"])
        .current_dir(&p.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut started = String::new();
    BufReader::new(run.stdout.take().unwrap())
        .read_line(&mut started)
        .unwrap();
    assert_eq!(started.trim(), "started");
    // The program must not keep the build lock for its whole lifetime.
    let lock = fs::File::open(&p.dir).unwrap();
    lock.try_lock().unwrap();
    drop(lock);
    p.ok(&["clean"]);
    assert!(!p.exists("build"));
    drop(run.stdin.take());
    assert!(run.wait().unwrap().success());
}

#[test]
fn a_compiler_keeps_the_lock_when_easypp_is_killed() {
    use std::fs::TryLockError;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let p = Project::new("interrupted-writer");
    p.remove("src");
    p.write("src/tests/hello.c", "int main(void) { return 0; }\n");
    let compiler = real_tool("clang");
    p.write(
        "tools/clang",
        r#"#!/bin/sh
for arg do
    if [ "$arg" = -c ]; then
        : >compiler-started
        tries=0
        while [ ! -e compiler-release ] && [ "$tries" -lt 1500 ]; do
            sleep .02
            tries=$((tries + 1))
        done
        exit 1
    fi
done
exec "$REAL_CLANG" "$@"
"#,
    );
    fs::set_permissions(p.dir.join("tools/clang"), fs::Permissions::from_mode(0o755)).unwrap();
    let original_path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(
        std::iter::once(p.dir.join("tools")).chain(std::env::split_paths(&original_path)),
    )
    .unwrap();
    let log = fs::File::create(p.dir.join("interrupted.log")).unwrap();
    let mut build = Command::new(easypp())
        .args(["test", "--release"])
        .current_dir(&p.dir)
        .env("PATH", path)
        .env("REAL_CLANG", compiler)
        .stderr(Stdio::from(log))
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let compiler_reported_progress = || {
        fs::read_to_string(p.dir.join("interrupted.log"))
            .unwrap_or_default()
            .contains("still producing build/release/obj/tests/hello.c.o")
    };
    while !compiler_reported_progress()
        && build.try_wait().unwrap().is_none()
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    build.kill().unwrap();
    build.wait().unwrap();
    let competing_writer = fs::File::open(&p.dir).unwrap();
    let acquired = competing_writer.try_lock();
    p.write("compiler-release", "");
    assert!(
        p.exists("compiler-started") && compiler_reported_progress(),
        "{}",
        fs::read_to_string(p.dir.join("interrupted.log")).unwrap()
    );
    assert!(matches!(acquired, Err(TryLockError::WouldBlock)));
    p.ok(&["clean"]);
    assert_no_runtime_stages(&p);
}
