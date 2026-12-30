# CUDA, HIP and HPC

[Documentation index](README.md)

## CUDA

With the NVIDIA CUDA Toolkit and its supported host compiler installed, put
`nvcc` on `PATH`. easypp compiles `.cu` files as CUDA C++20. They can be
executables, tests, or part of a library under `src/libs/`. An executable that
uses one of these libraries links the CUDA runtime automatically. C and C++
files use the host compilers by default. CUDA projects use UndefinedBehaviorSanitizer
for their host code in Debug builds.

To build the same C++ sources for CPU and GPU, add `cuda_sources` to a
[project option](build.md#project-options) in `easypp.conf`.

```toml
[options]
cuda = { define = "ENABLE_CUDA", cuda_sources = ["src/libs/math", "src/bin/demo/kernel.cpp"] }
```

```sh
easypp build                 # Host C++ compiler
easypp build --with cuda     # NVCC for math and kernel.cpp
easypp build                 # Host C++ compiler again
```

Use `cuda_sources = ["src"]` for all ordinary C++ files under `src/`.
You can also select individual files, folders or glob patterns. C files and
C++ module interface extensions keep their original language. A `.cu` file
always uses NVCC when included in the build. Use `paths` on the same option
for files that should only be built with CUDA enabled.

If a library needs NVCC extensions, put its flags in the project's `.env`
or a file selected with `--env`. For example, INQ's GPU headers use device
lambdas.

```dotenv
NVCC_PREPEND_FLAGS="--extended-lambda --expt-relaxed-constexpr"
```

Easypp tracks `NVCC_PREPEND_FLAGS`, `NVCC_APPEND_FLAGS` and `NVCC_CCBIN`
when reusing CUDA objects and checking frozen CUDA builds.

The `nvcc` in NVIDIA's HPC SDK works too, with GCC as the host compiler. The SDK's
own `nvc` and `nvc++` do not work as `CC` and `CXX`. Version 24.11 has no C23 and no
sanitizers, and it rejects flags that easypp passes. Set `CC=gcc` and `CXX=g++`
if your module selects them.

On the first CUDA build, easypp asks for an architecture. The suggested value
uses the first visible NVIDIA GPU's compute capability and the targets that
`nvcc` supports. A noninteractive build accepts the recommendation
automatically. When GPU detection is unavailable, the initial choice is nvcc's
default architecture. For automatic choices, easypp checks the visible GPU and supported targets
again on subsequent invocations. Without a visible GPU it uses the saved
selection. An explicit choice, including `cuda-arch default`, stays pinned
across debug, release and `--no-cache` builds within the same project
environment. For example, `easypp cuda-arch sm_90 --environment lab`
leaves the local GPU setting unchanged. Choices saved by older versions
remain pinned because their origin is unknown. See it with `easypp info`; CMake exports
carry over a selected architecture. `easypp clean` removes the saved choice.

Use `easypp cuda-arch sm_86` to change the saved target without cleaning.
If an option selects all CUDA sources, use `easypp cuda-arch sm_86 --with cuda`.
`easypp cuda-arch default` restores nvcc's default, and `easypp cuda-arch`
offers the GPU-based recommendation in a terminal. The next build recompiles
the affected CUDA sources and relinks their targets.

CUDA kernels can call device functions defined in other CUDA sources in the
target or its static libraries. For native builds, EasyPP also passes external
static archives such as a CUDA library discovered through pkg-config to
NVCC's device linker. Changes to these archives trigger a new device link.
EasyPP runs device linking before host linking and carries the project CUDA
setup into CMake exports.

The [CUDA smoke project](../tests/fixtures/cuda) builds without a GPU. Its
`--gpu` argument launches a kernel and checks the result on a machine with
a working NVIDIA driver. The CUDA smoke test runs with `cargo test` when
`nvcc` is on `PATH`, and checks CMake export when CMake and Ninja are installed.

The [CUDA, GTK 4, and OpenMP Game of Life](https://github.com/tcanabrava/easypp-examples/tree/main/hpc/cuda/life) combines a GPU
simulation with a desktop interface and a headless CPU comparison.

### NCCL

Include `<nccl.h>` to use NVIDIA's library for communication between GPUs. easypp links
NCCL and the CUDA runtime, and `nvcc` must be on `PATH`. Calls to NCCL can be in `.cpp`
files. Only kernels and the code that launches them need CUDA compilation. We ran NCCL
2.32.7 on one GPU. We have not tried several GPUs or nodes.

### AMD GPUs

On Linux, install the AMD ROCm development files and put `hipcc` on `PATH`.
Use `.hip` files in `src/bin/`, `src/tests/` and `src/libs/`. Run
`easypp build` as usual. The [HIP example](../tests/fixtures/hip) compiles
a kernel and calls a host function from the same library without launching
the kernel, so you can run it without an AMD GPU.

easypp compiles each `.hip` file with `hipcc` as HIP C++20. C and C++ files
keep their host compilers. Programs that use HIP directly or through a
library link the AMD HIP runtime (`libamdhip64.so`) automatically.
Including `<hip/hip_runtime.h>` or `<hip/hip_runtime_api.h>` in host code
also selects the runtime. easypp looks for the headers and library under
`HIP_PATH`, then `ROCM_PATH` if unset, otherwise under the installation
that contains `bin/hipcc`.

By default `hipcc` chooses the GPU architecture. To build for a specific
GPU, add a [compile rule](build.md#source-selection-and-compiler-flags)
to `easypp.conf`. For example, to target `gfx906` for one source file:

```toml
[[compile]]
path = "src/bin/demo.hip"
flags = ["--offload-arch=gfx906"]
```

HIP builds use static project libraries and separate compilation of each
file. Keep device functions in the kernel's translation unit, for example
in an included header. Cross-file device linking and automatic RCCL
discovery are outside the current support.

### Kokkos on a GPU

Set `CMAKE_PREFIX_PATH` to the folder where Kokkos is installed. Then choose one way.

- Keep the `.cpp` files and set `CC=gcc` and `CXX` to the `bin/nvcc_wrapper` of Kokkos.
  Add `-std=c++20` in a `[[compile]]` rule if your `nvcc` does not support C++23.
- Rename the sources to `.cu` and add the flag `--extended-lambda`. Unless Kokkos was
  built with relocatable device code, also add `--relocatable-device-code=false`.

We tried both with Kokkos 4.5.1, CUDA 12.6 and GCC 13.2.

## Moving an existing code to easypp

[LULESH](https://github.com/LLNL/LULESH) is a small MPI and OpenMP code, so it
makes a good first try. From an empty folder, run

```sh
git clone https://github.com/LLNL/LULESH upstream
mkdir -p lulesh/src/bin/lulesh
cp upstream/*.cc upstream/*.h lulesh/src/bin/lulesh/
cd lulesh
```

Then create `easypp.conf`.

```toml
[[compile]]
path = "src/bin/lulesh"
flags = ["-w", "-O3", "-DUSE_MPI=1"]
```

Run `easypp build --release`. The program is `build/release/bin/lulesh`. In a Slurm
allocation with 8 tasks, start it with `easypp run --release -- -s 10`. Elsewhere use
`mpirun -np 8 build/release/bin/lulesh -s 10`.

For your own code, start from its Makefile or CMake files.

1. Load your toolchain module and set `CC` and `CXX`, for example to `icx` and `icpx`.
   Easypp uses Clang or GCC when you set neither.
2. Copy each program into `src/bin/<name>/` and each library into
   `src/libs/<name>/`. Leave out files that the original build does not compile, or
   list them in `exclude`.
3. Copy the `-D` macros into a `[[compile]]` rule. You can leave out the MPI and
   OpenMP flags, because easypp finds those in the sources.
4. Add `-w` if the code has warnings that easypp treats as errors.
5. Add `-O3` or `-march=native` if you need it. Release builds use `-O2`, and a
   compile rule comes later on the command line, so it wins.
6. If the original build generates headers, copy them or write a
   [project generator](build.md#project-specific-generators).
7. Add `-Isrc/libs/<name>` when other folders include a library's headers
   without its folder name.
8. If a compiler's own headers fail, choose the C++ version that the code was
   written for, for example `-std=c++17`. Easypp uses C++23.
9. Run the same input with both builds and compare the results.

The [comparison](comparison.md#existing-hpc-codes) shows how this went for LULESH, HPCG,
miniFE, Quicksilver and LAMMPS.

## HPC module environments

Declare site settings under a [project environment](build.md#project-environments)
in `easypp.conf`. Use `--environment hpc` to select it from a login shell
without initialized Lmod. `--environment local` skips the cluster settings
but preserves variables already exported by your shell.

Projects without environment tables can still discover modules automatically
in an initialized Lmod shell. Easypp saves those choices in `easypp.lock`.

If CMake installs a Fortran library into `build_prefix`, set
[`pkg_config_prefix = "build_prefix"`](build.md#system-dependencies) at the
top of `easypp.conf`. Easypp can then find its `.pc` file and follow
`Requires: ompi-fort` through the Open MPI module. Leave `PKG_CONFIG_PATH`
out of `.env` so it keeps the module's directories.

Run each CMake step with [`easypp exec`](build.md#run-an-external-tool)
to share the project's modules and pkg-config paths. Pin any modules CMake
needs on the first run in `[environment.hpc.lmod]`. Easypp can replay saved
modules here, but it only searches for new header providers during the
subsequent build.

```sh
easypp exec --environment hpc -r -- cmake -S . -B build-fortran -DCMAKE_INSTALL_PREFIX="$PWD/build_prefix"
easypp exec --environment hpc -r -- cmake --build build-fortran
easypp exec --environment hpc -r -- cmake --install build-fortran
easypp build --environment hpc -r
easypp test --environment hpc -r
```

For a reproducible build, load your stack and run `easypp build --release
--report` on a compute node. Save `build/environment/hpc/release/build-report.json` for the
`hpc` profile or `build/release/build-report.json` for the default build. In another allocation, reload the same stack and run
`easypp build --release --frozen path/to/build-report.json`. Frozen builds
compare the environment before compilation and skip module discovery.

On Linux with loaded modules or Slurm, the report includes an `hpc` section.
It records the cluster name when available, CPU model and features,
SHA-256 hashes of modulefiles listed in `_LMFILES_`, and installed
`.eb` recipes found in `EBROOT*/easybuild/` directories. Changes invalidate
discovery and build caches, including easypp's compiler cache namespace.
Job IDs and node names are excluded so equivalent nodes can share builds.
An unreadable file has a null digest. Files the environment does not expose
and upstream recipes that have not been installed are outside this check.

Load the compiler and libraries in the shell that runs easypp. Native builds
honor `CC` and `CXX` as compiler executables. With neither set, easypp prefers
Clang and falls back to GCC. It reads `CPPFLAGS`, `CFLAGS`, `CXXFLAGS`,
`LDFLAGS`, and the active pkg-config paths. Keep the same module stack loaded
when running the program. Named C++ modules and header units require Clang.

On Aion, load `toolchain/gompi/2023b` and run `easypp run --release` from
`tests/fixtures/mpi-openmp` inside a Slurm allocation. The fixture uses the MPI
package exposed by the loaded stack and the selected compiler's OpenMP runtime.
When MPI is missing, easypp checks visible Lmod modules while keeping the
loaded toolchain active. A build reports competing MPI providers if it cannot
choose one from the current environment. When `CPATH` already leads to an `mpi.h` and
its library is installed beside it, as in Intel's MPI modules, easypp uses that MPI.

If Easypp reports that an MPI module is already loaded but its headers
only work after reloading it, check `.env` and `--env` for assignments to
`PKG_CONFIG_PATH` or `CPATH`. Even an empty assignment replaces the paths
provided by the site. Omit the assignment to inherit those paths.

For CUDA projects in an Lmod environment, easypp looks for a visible CUDA
module when it finds CUDA sources and `nvcc` is missing. Build and run from
the GPU allocation to use automatic GPU architecture detection. At ULHPC,
use an Iris GPU allocation for CUDA kernel execution.

The HPC examples cover communication and dependency setup.

- [Estimating pi](https://github.com/tcanabrava/easypp-examples/tree/main/hpc/mpi/hpc-pi) combines independent partial sums with an MPI reduction.
- [Heat diffusion](https://github.com/tcanabrava/easypp-examples/tree/main/hpc/mpi/hpc-stencil) exchanges boundary values between neighboring MPI ranks at every step.
- [Distributed Mandelbrot](https://github.com/tcanabrava/easypp-examples/tree/main/hpc/cuda/hpc-fractal) combines MPI, OpenMP, and CUDA to render and gather an image.
- [Spectral heat diffusion](https://github.com/tcanabrava/easypp-examples/tree/main/hpc/mpi/hpc-spectral) combines MPI, FFTW, HDF5, and xxHash and exercises Lmod and EasyBuild.

In a Slurm allocation, `easypp run` builds the selected
executable once on a compute task, then launches it in a separate step.
An executable that links MPI uses the allocation's task count. EasyPP checks
the executable and its local libraries, including MPI link flags supplied by
installed packages. The application can leave MPI headers private to the
library that uses them. Other executables use one task. OpenMP defaults to
the number of CPUs per task. easypp generates `run.slurm` on the first
successful build for a Slurm run and reuses it on later runs. Edit that file to
customize the application step.

Inside Slurm, easypp limits parallel build and test jobs to the smaller of
the CPUs available to the process and `SLURM_CPUS_PER_TASK` (one if unset).
This also caps an explicit `--jobs` request. EasyBuild receives the same
CPU ceiling through `--max-parallel`, with a maximum of 16 unless you set
`EASYBUILD_MAX_PARALLEL`. The application step sets `OMP_THREAD_LIMIT` to
the CPUs per task or a smaller inherited limit. Other thread pools, such
as those provided by math libraries, may need separate settings.

Run from a project directory shared by all allocated nodes. Before releasing
the build lock, easypp copies the executable, linked project shared libraries
and generated `gen/share` files into a private `.easypp-slurm-*` directory.
Each rank uses the same read-only copies even if another job rebuilds or
cleans the project. Project `data/`, external libraries and input files
remain live. Keep them available and unchanged throughout the run.

The temporary JSON plan at `$EASYPP_SLURM_PLAN` records SHA-256 hashes of
the copies under `sha256`. Easypp verifies the files once before invoking
the launcher. A custom `run.slurm` can save this plan for an
experiment. Keep the launcher in the foreground until all ranks finish.
Easypp removes the directory when the launcher returns.

After loading the build's modules, each rank checks the absolute modulefile
paths and SHA-256 hashes that were readable through `_LMFILES_` during the
build. If a file changed, disappeared or is no longer in the active stack,
the rank stops before starting the program. Check the named modulefile and
rerun or resubmit the job. Modules without a readable file at build time
still use name-based replay. External libraries can change independently
of their modulefiles.

To run from a Slurm login node, add a `[environment.hpc.slurm]` section to `easypp.conf`. For
example, this requests one node and two tasks.

```toml
[environment.hpc.slurm]
nodes = 1
tasks_per_node = 2
cpus_per_task = 2
time = "00:05:00"
```

Run `easypp run --environment hpc` to request these resources via
`salloc` when no allocation is active. In an initialized Lmod shell,
`easypp run` selects this environment automatically.
Optional allocation settings include `account`, `memory` (per node, e.g.
`"8G"`), `partition`, `qos`, `constraint`, and `gpus_per_node`. An existing
allocation supplies the task and CPU counts. Without
`[environment.hpc.slurm]` or an active allocation, `easypp run` runs locally. Invoke easypp from
the allocation shell to let it manage the build and launch steps.

For one GPU per MPI rank, add these settings under `[environment.hpc.slurm]` on a site
that supports per-task GPU requests.

```toml
gpus_per_task = 1
cpu_bind = "cores"
```

For a new allocation, `gpus_per_task` requests GPUs for each task. If you
also specify `gpus_per_node`, that total must cover all tasks on a node.
In an existing allocation, the application step must fit the GPUs already
reserved. Slurm supplies the default per-task GPU binding. Use `gpu_bind`
to override it, for example `"closest"` for locality. The binding strings
follow `srun --cpu-bind` and `--gpu-bind` syntax. Explicit options in a
custom `run.slurm` take precedence.

For MPI launches, easypp checks `srun --mpi=list`. Set `mpi = "pmix_v6"`
under `[environment.hpc.slurm]` to select that specific installed plugin. With `mpi = "auto"`
or no setting, easypp honors `SLURM_MPI_TYPE`, then prefers `pmix` and
falls back to `pmi2` if PMIx is unavailable. An unavailable explicit choice
stops the MPI launch. Serial launches set `SLURM_MPI_TYPE=none`. Array
tasks that reuse a serial launch plan skip the MPI plugin query.
The installed MPI library must also support the selected interface.
For PMIx launches, automatic Lmod discovery considers MPICH when
`mpichversion` reports `--with-pmi=pmix` in the candidate environment.
It skips automatic installation of unverified MPICH recipes. Already
loaded or explicitly configured MPI providers remain your choice.

When requesting an allocation, easypp prints the node, task, and CPU
counts and leaves Slurm's queue messages visible. Once a job is allocated,
easypp reports elapsed time if the compute-node build step takes more than
10 seconds. Slurm may still be starting the step, or the build may still be
running on the node.

### Slurm batch jobs

On Linux, use `easypp jobs submit` on a login node to queue a native executable
from `src/bin`. For a project with one executable, try

```sh
job=$(easypp jobs submit --backend slurm --release --no-provision)
easypp jobs "$job"
easypp jobs logs "$job"
easypp jobs "$job" --json
```

Submission prints the job ID as soon as `sbatch` accepts the request.
The build starts on a compute node when the allocation begins. With
multiple executables, name one and pass its arguments after `--`, as in
`easypp jobs submit --release simulation -- "case one"`.

The request uses the same `[environment.hpc.slurm]` resources as `easypp run`. Without that
section it requests one node, one task and one CPU. Choose a partition,
account and time limit in `easypp.conf` if your site requires them.

Before calling `sbatch`, easypp freezes a copy of the project, including
`.env`, the selected `--env` file, `easypp.conf`, `easypp.lock` and any existing
`run.slurm`.
Submissions by the same user in the same project share identical frozen
inputs, executables, project libraries and generated runtime data. Each
submission keeps its own launch plans and results. Keep the project
directory accessible at the same path on compute nodes. The submission
stores its own copy of easypp, so an upgrade can proceed while jobs are
queued. Compute nodes need Linux procfs, Bash, `sha256sum` and permission
to run executables from the project filesystem. Jobs queued by older
versions still need the original easypp installation.
See [batch experiments](experiments.md) for backend selection, storage
requirements and the limits of reproducibility.

- `easypp jobs` shows project history. With a numeric ID it queries
  `squeue` and falls back to `sacct` after the job leaves the queue.
  If all matches are restored submissions, it reads the saved records
  offline. This also applies to a restored array's preparation job ID.
  Use `--json` to see build provenance and available per-step accounting
  for all matching submissions, including IDs shared by different clusters.
- `easypp jobs logs 123` reads `slurm-123.out` in the submission directory.
  Older submissions still use the project root. If a number was reused,
  [select a submission](experiments.md#reading-logs) with `--submission`.
  Without an ID, easypp shows the most recently modified log.
- `easypp jobs cancel 123` asks Slurm to cancel job 123 if it is named `easypp`.
  In a project, easypp checks for duplicate IDs and verifies the recorded
  cluster when known. [Check the ID first](experiments.md#arrays-and-cancellation).
  The name is shared across projects.
- [`easypp jobs archive 123`](experiments.md#archiving-finished-experiments)
  saves a finished submission in a private compressed file. Use the
  array ID for all tasks and their preparation job. The original stays
  in place unless you pass `--remove`.

For a parameter sweep, `easypp jobs submit --array 0-15%4 --release simulation`
queues one preparation job followed by 16 tasks with at most four running
at once. The preparation job uses one node and one task, keeping the
profile's CPU count per task, GPU settings, constraints and time limit.
It checks the incremental cache on the compute node and builds as needed.
The array uses Slurm's `afterok` dependency with `--kill-on-invalid-dep=yes`.
A failed preparation prevents execution. If array submission itself fails,
the already submitted build remains visible by its own job ID.

Each array task requests the full profile. When its build key differs,
for example on a different CPU model, one worker prepares the new
executable under a lock. Other compatible tasks can then launch it.
Run [`easypp jobs --builds 123`](experiments.md#inspecting-provenance)
to see which CPUs prepared builds for array 123 and whether easypp reused
the outputs. The command reads the project history and works without Slurm.

Read `SLURM_ARRAY_TASK_ID` in the program to select inputs. For array 123, use
`easypp jobs logs 123_2` to read `slurm-123_2.out` and `easypp jobs 123_2`
to inspect task 2. **`easypp jobs cancel 123` cancels the entire array.**
Use `easypp jobs cancel 123_2` for just task 2.

### Testing with ReFrame

`easypp test` uses the native runner by default. Keep ordinary C and C++
tests in `src/tests/`. To run those same tests through ReFrame, load the
site's ReFrame module or install it separately with `pipx install reframe-hpc`.

```sh
reframe -V
easypp test --backend reframe --release --results results.json
```

To select ReFrame only when the `hpc` environment is active, add this setting
to `easypp.conf`.

```toml
[environment.hpc]
test_runner = "reframe"
```

Use `easypp info --environment hpc` to see the selected environment, test runner
and project check paths. `easypp test --list --environment hpc` also lists test
executables declared by the generator plan. Both work without ReFrame installed
and leave the Python checks unimported.

`easypp test --environment local` keeps using the native runner. An explicit
`--backend native` or `--backend reframe` overrides the environment. If the
selected ReFrame executable is missing, the command fails before compilation.
Use the native runner for cross targets.

Easypp builds once in the invoking shell. ReFrame schedules and launches the
staged executables. On sites that restrict login-node builds, run Easypp
inside an allocation. Keep the project on a shared filesystem and select a
[ReFrame site configuration](https://reframe-hpc.readthedocs.io/en/stable/configure.html)
with a runtime environment compatible with the build. Use `RFM_CONFIG_FILES`
and `RFM_SYSTEM` to select the configuration and system or partition.
ReFrame's generic configuration runs locally. Easypp's `run.slurm` settings
do not apply. Inside an existing allocation, a ReFrame partition with the
`local` scheduler and `srun` launcher can use the allocated nodes directly.

Easypp normally stages ReFrame files under `.easypp-runtime`. If the
project path contains spaces or characters ReFrame interprets, Easypp
creates a temporary directory in the nearest writable ancestor with a
usable path. If none is available, Easypp uses the system temporary
directory. Set `TMPDIR` to a shared path without spaces in that case.
For check paths containing a dollar sign or backtick, Easypp stages a
copy of the check to keep the path literal. Use `EASYPP_PROJECT_ROOT`
to locate project data since the copy has a different `__file__`.

Each portable test runs from the project root as a single task for every
selected partition and programming environment. With ReFrame's `slurm` or
`squeue` scheduler, portable tests request one CPU per task by default.
This keeps a new batch job's CPU request consistent with its `srun` step
even when Easypp runs inside a larger allocation. With the `local` scheduler
and `srun` launcher, Easypp sets `--nodes=1 --ntasks=1` on the portable test
step so it runs once even in a multi-node allocation. It receives arguments
after `--` and uses `--timeout` as its job time limit. A name filter selects
only portable tests.

Slurm can round a requested limit up to whole minutes. For example, on
Aion a 20-second request became a one-minute limit. A portable test using
ReFrame's `slurm` scheduler must reach `COMPLETED` and exit with code zero
to pass. A job that reaches `TIMEOUT` has `outcome: "timed_out"` even when
Slurm records exit code zero. A job cancelled directly in Slurm counts
as `interrupted`. If a job runs out of memory, loses its node, fails to
boot or misses its scheduling deadline, Easypp reports an execution error
during the run. The JSON field `reframe.job_state` keeps the scheduler
state when ReFrame reports it.

On sites without Slurm accounting, ReFrame's `squeue` scheduler can tell
when a job leaves the queue but cannot recover its exit code. For portable
tests, Easypp saves the launcher's exit code in the shared stage for that
job. A missing exit record is an execution error. Read `outcome` and
`exit_code` together. With `squeue`, `reframe.job_state` can say `COMPLETED`
even when the test failed. Leave ReFrame's `trap_job_errors` disabled for
this scheduler because it checks the unavailable scheduler exit code.

For MPI layouts, output checks or performance measurements, add Python
checks under `easypp/reframe/`. See the [two-node hybrid check](../tests/fixtures/mpi-openmp/easypp/reframe/hybrid.py).
An unfiltered ReFrame run discovers these files recursively, builds the
programs in `src/bin/` alongside the portable tests, and exposes the staged
program directory as `EASYPP_BIN_DIR` and the project root as
`EASYPP_PROJECT_ROOT` to the checks. Set task counts, arguments and time
limits in the checks themselves. When submitting a new Slurm job from
inside an allocation, set `num_cpus_per_task` explicitly in project checks
to avoid inheriting a conflicting CPU count. When using the `local` scheduler with plain
`srun`, match the allocation to the check's rank layout or set the step
options in the check. Plain `srun` inherits the allocation's task count.
Use `easypp test --backend reframe --list`
to list test names and check file paths without importing Python or building.

To try the hybrid check, start a Slurm allocation with two nodes, one task
per node and two CPUs per task. Load the site's MPI toolchain and ReFrame.
From the Easypp checkout, select the [example allocation configuration](../tests/fixtures/mpi-openmp/easypp/allocation.py)
for this command only.

```sh
cd tests/fixtures/mpi-openmp
RFM_CONFIG_FILES="$PWD/easypp/allocation.py" RFM_SYSTEM=allocation:cpu \
  easypp test --backend reframe --release --no-provision
```

The check expects two MPI ranks and four OpenMP threads in total. On Aion
we used `toolchain/gompi/2023b` with `CC=gcc`, `CXX=g++` and
`SLURM_MPI_TYPE=pmix_v6`. Use the MPI settings for your site.

ReFrame can filter checks by system and programming environment. If its
loader warns that a check path is missing or it skipped a test or file, Easypp reports a run
error even when the remaining checks pass. Keep ReFrame's standard warning
output enabled. ReFrame 4.7 and 4.11 omit these load errors from the JSON report.
When ReFrame produces a readable report, Easypp keeps completed cases in
both JSON and Markdown alongside the run error. Check the overall status
before interpreting individual passes.

Use `--results results.json` to retain one result per case. The terminal and
Markdown reports identify the environment, for example
`check @matrix:cpu+debug`. JSON keeps the name `check` and stores the system,
partition, environment, job ID, performance values and original verdict under
`reframe`. With the `slurm` scheduler, `reframe.job_id` identifies the batch
job. With the `local` scheduler it is a local process ID, even when the
launcher is `srun`. Cases are sorted by name, system, partition and environment.
If a site wrapper enables retries, `reframe.attempts` counts how many times
that case ran. The result, job ID, duration and measurements describe the
last attempt. A case that passed on the first attempt remains in the report
when ReFrame retries other cases. Easypp reports a run error if the declared
case count disagrees with the list or if a case appears twice in one attempt.

On Unix, pressing Ctrl+C or sending `SIGTERM` to Easypp during a test run
asks ReFrame to cancel its jobs. Easypp waits for ReFrame to exit before
removing the stage. With `--results`, the report sets `interrupted` to
`true` and keeps the cases ReFrame reported. If you interrupt discovery
before ReFrame writes a report, the selected Easypp tests count as `not_run`.

Use `outcome` to assess the check and `exit_code` to inspect the program.
A check that expects the program to reject invalid input can pass with a
nonzero exit code. A failure marked as expected by ReFrame has
`outcome: "passed"` and `reframe.result: "xfail"`. Markdown labels it
`Passed (expected failure)`. An unexpected success fails the check.
If a check cannot finish setup, Easypp records `outcome: "error"` and
`reframe.fail_phase: "setup"`. The overall error phase is `run` because
Easypp has already built the executables. A check explicitly reported as
`skip` also counts as an execution error and retains `reframe.result: "skip"`.

For failed jobs, Easypp collects up to 256 KiB each of stdout and stderr
from the private stage before cleanup. If a log is unavailable, Easypp uses
any excerpt ReFrame included in its report.

With `--report`, Easypp records the resolved ReFrame executable, selected
check files and site configuration files from `RFM_CONFIG_PATH` and
`RFM_CONFIG_FILES`. When running project checks, Easypp also includes
all visible Python sources under `easypp/`, including helpers that a
check imports dynamically. It hashes these files before and after compilation.
`--frozen` also compares the recorded `RFM_SYSTEM`, module settings, Python
search path, Slurm MPI type and OpenMP thread settings. See
`test_invocation.reframe` in the test build report for the exact values.
Record a new reference if your older report lacks this section.

Pin the ReFrame package and external Python imports separately. The executable
hash covers the entry point, which may be a wrapper. Easypp cannot infer
configuration supplied inside a wrapper or the host selected by autodetection.
Set `RFM_SYSTEM` explicitly when replaying a run across hosts.

### Module discovery and provisioning

Easypp first loads pinned modules, including those saved in `easypp.lock`.
It then prepares the selected package manager's dependencies. Header probes
use the same environment and debug or release packages as the build.
With `--no-provision`, missing package metadata stops the build before
automatic module discovery.

For unresolved headers and required build tools in an Lmod environment, easypp
looks for visible module families that can supply them. It checks headers with
the compiler and linker, and checks tools by running their version command.
It rejects candidates that would unload an active module. If more than one
module works, list your choice in `easypp.conf`. Installed EasyBuild modules in
`EASYBUILD_PREFIX/modules/all` are also available for discovery.

The scan ignores include examples in Markdown files. A vendor excluded in
`easypp.conf` contributes neither source files nor its own include directory
to module discovery.

Code behind a macro such as `HAVE_CUDA` needs a module only when your flags turn
it on. Easypp asks the compiler, using the `[[compile]]` rules, `CPPFLAGS` and the
compiler flags. In a project with an `easypp/generate.py` script, all such headers
count, because the script can write the header that defines the macros.

When no matching Lmod module is visible, easypp searches the configured
EasyBuild recipe index if `eb` is available. It provisions a unique recipe
for the active toolchain when the dry run has only that recipe to install.
Use an explicit recipe in `easypp.conf` to choose between versions or install
additional missing dependencies.

Pass `--no-provision` on clusters where packages are provisioned separately.
Easypp can still discover and load installed modules, including modules under
the EasyBuild prefix. If replaying `easypp.conf` needs a missing module, install
it separately before retrying.

Use `easypp build --verbose` or `easypp run --verbose` to see which Lmod
candidates were tried, why a candidate was rejected, and when discovery
falls back to EasyBuild. Failed header probes include a short compiler or
linker diagnostic. Failed tool probes show the error or exit status from
the version command. If a version check, header probe, Lmod lookup, or
EasyBuild search, dry run, or installation takes more than 10 seconds, easypp prints what
it is waiting for and the elapsed time on standard error. These progress
messages also appear without `--verbose`. EasyBuild installation output
continues to stream while the recipe builds.

After a successful build, Easypp records automatically selected modules
and EasyBuild recipes under the selected environment in `easypp.lock`.
The `supplies` table maps each discovered module and recipe to the headers
or tools it provided. Builds replay only the entries needed by the selected
targets, including their libraries. For example, a serial test can run
without a module used only by the MPI executable. Explicit module pins
always apply. Older records without probe data replay the full stack.

Keep the site's base toolchain available when replaying the file. Easypp
repeats discovery if you change a module pin, an EasyBuild recipe, or the
selected package manifest. This includes package lists from libraries.
Changing Slurm resources or a manifest that the environment overrides
keeps the saved choices valid.

For each pinned or automatically selected recipe, Easypp checks the file
in the project root and directly inside project directories listed in
`EASYBUILD_ROBOT_PATHS`. Editing, adding or removing a matching file makes
the next build rediscover providers. Unrelated recipes and site directories
outside the project are excluded. Explicit module pins still apply. If the
module is already installed, Easypp can reuse it. To deploy a changed recipe,
rebuild it with EasyBuild or give the module a new version.

To rediscover all modules, remove `easypp.lock` before rebuilding. Provider-specific
locks such as `conan.lock` and `spack.lock` retain their existing roles.

For repeated experiments, keep the same EasyBuild prefix on compatible
nodes and retain `easypp.lock`. The prefix lets new checkouts reuse the installed
software. The file lets easypp load the selected providers directly and
continue discovery for any new dependencies. Launch with `easypp run` or
load the same modules before starting the executable directly. A fresh
shell can otherwise load a different version of a shared library.

On native builds, the initial header check and the build can share
compiler and package discovery data for the active module stack.
Changing a tracked modulefile or recipe invalidates that data. Easypp also
checks whether a compiler search directory such as a `CPATH` entry has
appeared or now points to a different SDK. Use
`--no-cache` to force fresh detection. A build with `--report` also
detects the environment afresh. Candidate modules still undergo the
compiler and linker checks before selection.

```toml
[environment.hpc.lmod]
modules = ["mpi/OpenMPI/4.1.6-GCC-13.2.0", "system/CUDA/12.6.0"]

[environment.hpc.easybuild]
recipes = []
```

For modules you want EasyBuild to provision, list the exact `.eb` recipe
filenames in `environment.hpc.easybuild.recipes` and their resulting module names in
`environment.hpc.lmod.modules`. Easypp runs EasyBuild from the directory containing
`easypp.conf`, even when you start the build from a subdirectory.
During replay, easypp asks Lmod to load the missing modules together in
the recorded order. Each MPI rank checks its own environment. If the
group fails, omits a requested module or displaces an active module,
easypp discards the changes and retries one module at a time. Individual
loads must also preserve active modules.

If an individual load fails and recipes are configured, easypp checks
`module is-avail` before provisioning. Only a
confirmed missing module triggers a dry run of the listed recipes. The
plan must include that exact module among the pending installations.
If another job has already installed it, easypp retries the load and
continues checking the remaining modules. It runs the installation at
most once for the listed recipes during replay.
Easypp uses an explicit `EASYBUILD_PREFIX` unchanged. `easypp jobs submit`
preserves the exported value across Slurm login shell initialization.
A project `.env` or `--env` file can still override it. The default is
`~/.local/easybuild` outside Slurm. Inside a Slurm job the default adds
a subdirectory keyed by CPU architecture, model and features. This keeps
native builds for different processors separate on shared storage.
To reuse an older installation on a compatible CPU, set
`EASYBUILD_PREFIX=$HOME/.local/easybuild` explicitly and export it.
EasyBuild must be available in the invoking environment. When
`EBVERSIONEASYBUILD` identifies version 5 or later, easypp allows up to
300 seconds to wait on [EasyBuild installation locks](https://docs.easybuild.io/locks/).
Explicit `EASYBUILD_WAIT_ON_LOCK_LIMIT` and legacy `EASYBUILD_WAIT_ON_LOCK`
environment settings take precedence. If another job installed the requested
module during discovery, easypp tries loading it from the shared prefix.

## Recipes for EasyBuild and Spack

On Linux, easypp can write the recipe that installs your project for everyone
on a cluster. Set a `version` in `easypp.conf`, load your toolchain module and
run one of these commands from the project.

```sh
easypp package --format easybuild
easypp package --format spack
```

Each command writes a recipe and a source archive under `build/packages`
without compiling the project. The archive contains your sources and the
[CMake files](build.md#toolchain-and-development-commands) for them, so the site can build the
project without easypp. The recipe does not build your tests. The archive leaves out
hidden files such as `.env` and, in a Git repository, the files Git ignores.
Look through it before you share it.

To install an EasyBuild recipe, run `eb` in the folder that holds both files.

```sh
cd build/packages/easybuild
eb *.eb
```

The Spack files form a package repository. Its name comes from the project,
here `simulation`.

```sh
spack repo add build/packages/spack/spack_repo/easypp_simulation
spack install simulation
```

easypp looks up which installed package supplied each library. EasyBuild and
Spack both keep a record in every installation, so the recipe gets the exact
name and, for EasyBuild, the exact version and toolchain.

- For an EasyBuild recipe, easypp loads modules like `easypp build` does. It
  adds the CMake and pkgconf packages that match the loaded compiler.
- For a Spack recipe, the libraries must come from Spack. List them under
  [`[dependencies]`](build.md#dependency-managers) in
  `easypp.conf`. The recipe keeps the versions and variants you ask for there.
- A library from anywhere else, such as `/usr`, becomes a comment in the
  recipe and a warning in the terminal. Add its package before you install.

A recipe builds the project with the
[project options](build.md#project-options) that you select when you write it:

```sh
easypp package --format easybuild --with ssl
```

The EasyBuild recipe gets a `versionsuffix` such as `-ssl`, so a site can install several
variants side by side. A Spack recipe names the options in its description but keeps the
same package name, and replaces the recipe of another variant. Use `--output-dir` to keep
both.

Fill in the description and homepage before you publish a recipe. A Spack
recipe reads the archive from its own folder until you replace `url` with the
address of a release. The recipes need Spack 1.0 or newer. We installed the
generated recipes with EasyBuild 5.1.1 on Aion and with a development version
of Spack 1.3 on Arch Linux. The largest was LAMMPS, with EasyBuild.

These formats belong to the experimental
[`easypp package`](build.md#packages-experimental) command. They cannot be
combined with `--target` or with the archive formats in one run.

## Installing easypp with EasyBuild

For x86-64 Linux, the [EasyBuild recipe](../packaging/easybuild/easypp-0.1.0.eb)
installs a prebuilt easypp and generates a module. This also works on clusters
whose Rust modules are too old to build easypp. Use the
[release archive](releasing.md#installing-a-release)
`easypp-x86_64-unknown-linux-musl.tar.gz` for the matching version.

Copy the archive and the recipe to a shared cluster directory. In a compute
allocation, use the site's EasyBuild module to install into a user-owned prefix.

```sh
(
    module --force purge
    module load env/release/default tools/EasyBuild/5.1.1
    eb easypp-0.1.0.eb --sourcepath="$PWD" --prefix="$HOME/easypp-eb" \
        --module-naming-scheme=EasyBuildMNS --module-syntax=Lua
)
module use "$HOME/easypp-eb/modules/all"
module load easypp/0.1.0
```
