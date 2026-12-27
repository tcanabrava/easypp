# easypp-runner

Starts what the build produced: programs, debuggers and tests.

It focuses on

- **Staging.** `Stage` keeps the selected executables, their shared libraries
  and generated data available while they run, even if another easypp command
  rebuilds or cleans the project.
- **Programs.** `command` prepares a native or emulated program with its
  runtime data. `debug` starts it in lldb, or gdb when lldb is missing.
- **Tests.** `testrun` runs tests in parallel with a time limit each, shows the
  output of failures and writes result files. Its ReFrame adapter hands the
  same staged tests to ReFrame.

It never compiles anything. [easypp-build](../build/README.md) produces the
executables. Launching across Slurm ranks is the job of
[easypp-hpc](../hpc/README.md), and firmware images and kernel modules run
through [easypp-platforms](../platforms/README.md).

```sh
cargo test -p easypp-runner
cargo test --test cli test_runner::
```

[Code map](../../CODEMAP.md) ·
[Tests and diagnostics](../../docs/build.md#tests-and-diagnostics) ·
[Testing with ReFrame](../../docs/hpc.md#testing-with-reframe)
