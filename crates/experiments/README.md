# easypp-experiments

The engine behind `easypp jobs`. It runs a program in the background, once or
as an array, and keeps enough information to explain the results later. The
crate is empty on systems other than Linux.

It focuses on

- **Submission.** `submit` freezes the project's inputs and starts the work
  with a local supervisor or through Slurm. Later edits to the project do not
  affect a submitted job.
- **Execution.** `worker` runs inside the job. It prepares a private output
  directory for each task and records how the task ended.
- **History.** `status`, `logs` and `cancel` work on recorded jobs. A record
  covers the inputs, toolchain and results, plus resource usage when available.
- **Storage.** `usage` and `clean` measure and reclaim disk space. `archive` and
  `restore` move a finished submission in and out of a single file.

Slurm commands and the store of shared input files belong to
[easypp-hpc](../hpc/README.md). This crate decides what to submit and what to
remember about it.

```sh
cargo test -p easypp-experiments
cargo test --test cli experiments::
```

[Code map](../../CODEMAP.md) · [Batch experiments](../../docs/experiments.md)
