# easypp-hpc

Makes easypp work on a cluster, where libraries come from environment modules
and programs run through Slurm. The crate is empty on systems other than Linux.

It focuses on

- **Environment modules.** `replay` loads the modules a project has pinned.
  `discover` searches Lmod for modules that supply missing headers and tools,
  and `record` saves the choice in `easypp.lock`. When a module is missing,
  EasyBuild can provide it.
- **Slurm.** `slurm` builds once on a compute task, then launches the program
  across the allocation. `slurm::batch` holds the scheduler commands that
  submit, inspect and cancel jobs.
- **Shared objects.** `objects` stores immutable copies of inputs and
  executables, so launches and experiments can share them.

This crate talks to the scheduler but keeps no history of experiments. That is
the job of [easypp-experiments](../experiments/README.md). CUDA support is part
of [easypp-build](../build/README.md), because it also works without a cluster.

```sh
cargo test -p easypp-hpc
cargo test --test cli hpc::
cargo test --test cli slurm::
```

[Code map](../../CODEMAP.md) ·
[HPC module environments](../../docs/hpc.md#hpc-module-environments) ·
[Slurm batch jobs](../../docs/hpc.md#slurm-batch-jobs)
