# EasyPP follow-up from the INQ port

Initial review against EasyPP `e3196dc`. INQ now runs CMake through
`easypp exec -r -- cmake ...` and uses `build_prefix` for dependencies.
The optional `ulhpc` environment supplies the site modules.

**Scope.** Use INQ commit `cc76fc1f` as the pre-port baseline. Only fix INQ
problems introduced by our EasyPP port. If the origin is unclear, establish
it before scheduling a fix. Leave pre-existing INQ and submodule issues alone.
The EasyPP proposals below can use isolated fixtures.

## 1. Add a project-local dependency prefix

- [x] Add [`pkg_config_prefix = "build_prefix"`](docs/build.md#system-dependencies)
  to native discovery, module probes and CMake exports. Keep `.env` literal.
- [x] Cover `inq-fortran.pc` requiring `ompi-fort` from a simulated Lmod module,
  all three pkg-config directories and changes to transitive metadata.
- [x] Build six INQ programs and run `easypp test -r elpa_eigensolver` locally
  with the new prefix. A separate CMake export fixture also built and ran
  after moving the project.
- [x] Recheck prefix discovery on Aion and Iris with the fixture below.
- [x] Build again after installing INQ to the same prefix. EasyPP incorrectly
  chose the shorter `inq.pc` for `xc.h` and `xc_funcs.h`. It now recognizes
  the `lib` prefix and matching two-letter stems in a shared include directory.
  The regression in `tests/cli/dependency_managers.rs` adds an installed
  consumer to the prefix and checks both headers again.

## 2. Run external tools in the resolved environment

- [x] Add [`easypp exec -- cmake ...`](docs/hpc.md#hpc-module-environments).
  Prepare dependencies and replay pinned or saved modules before generated
  headers exist. The CLI tests cover package paths, the EasyBuild prefix,
  `--no-provision`, failed module loads, literal arguments and exit status.
- [x] Check configure, build and install locally with a simulated Lmod module
  and real `mpifort`. The C++ program used the installed Fortran library
  and a transitive pkg-config dependency from the module. The parent shell
  kept its original environment.
- [x] Run CMake's `pkg_check_modules` via `easypp exec` in a scratch copy of
  INQ. With only `pkg_config_prefix` configured for package lookup, CMake
  found the existing `inq-fortran.pc` and its Open MPI and FFTW dependencies.
- [x] Rebuilt EasyPP on Aion and tested the INQ profile in interactive
  allocations on Aion and Iris. EasyBuild provisioned Catch2, spglib and
  spdlog in separate prefixes. Through `easypp exec`, CMake built and installed
  a Fortran probe using MPI. Its C++ client found the local package and the
  modules, returned 42 and repeated the build without recompiling. Removed
  `easypp/activate.sh` from INQ. The profile still needs `EASYBUILD_PREFIX`
  and `EASYBUILD_ROBOT_PATHS`.
- [x] Ran the installed INQ hydrogen example on Aion and Iris CPUs and on
  an Iris V100. These runs needed explicit PMIx, an OpenBLAS search path
  and, on CUDA, the fmt definition and dynamic loader library.
- [x] Reproduced those requirements locally. EasyPP now detects MPI in
  package link flags, including through a local static or shared library.
  INQ exports the CUDA requirements through `inq-fortran.pc`. The unchanged
  example selected two tasks with a simulated Slurm launcher. Real two-rank
  Open MPI and local CUDA calculations agreed with the earlier cluster
  results to within 1e-15 Ha at 10, 15 and 20 Ha.
- [ ] Rebuild EasyPP and INQ on both clusters. Repeat the CPU calculations
  and the Iris GPU run without a custom `run.slurm`, extra OpenBLAS paths,
  `NVCC_APPEND_FLAGS` or manual `-ldl`. Verify two CPU ranks in the logs.

## 3. Track project-local EasyBuild recipes during replay

- [x] Reproduced stale replay after a same-size edit to a local recipe.
  [Replay](docs/hpc.md#hpc-module-environments) now checks the contents of
  configured and discovered recipes in the project root and directly inside
  project-local `EASYBUILD_ROBOT_PATHS` directories. The lockfile format and
  EasyBuild's exact module check are unchanged.
- [x] Tested copies of INQ's `ulhpc` profile and local Catch2 and spglib
  recipes with the site spdlog pin and simulated Lmod. Editing either local
  recipe invalidated the saved selection. An unrelated edit and moving the
  project preserved it. Already installed modules can still be reused.

## 4. Handle derived CUDA guards in external headers

- [x] Probe the CUDA runtime when scanning reaches the include, including
  adapters under `-Ivendor`. The regression in `tests/cli/cuda.rs` covers
  `ENABLE_CUDA` defining `ENABLE_GPU` indirectly with and without a generator.
  CPU builds work without `nvcc` and enabling CUDA still requires it.
- [x] Check inferred pkg-config providers that link `cuda`, `cudart` or
  `cublas`. A local INQ CPU build using `-Iexternal_libs/multi/include`
  with CUDA packages visible linked all six programs without CUDA flags.
  Neither the installed `inq.pc` nor the CMake config required CUDA.
- [ ] Recheck the port on a GPU node before removing the `-isystem` workaround.

## 5. Keep public includes consistent across builds and installs

**Decision.** Keep EasyPP's existing convention without adding configurable
public include roots. A public header has the same path relative to `src/libs/`
and the installed `include/`. Start the include with the library name and
keep any subdirectories.

| Source | Installed | Include |
|---|---|---|
| `src/libs/inq/inq.hpp` | `include/inq/inq.hpp` | `<inq/inq.hpp>` |
| `src/libs/inq/bomd/propagate.hpp` | `include/inq/bomd/propagate.hpp` | `<inq/bomd/propagate.hpp>` |

**INQ port.** We placed the original `src/inq/inq.hpp` under
`src/libs/inq/inq/inq.hpp`. EasyPP correctly preserved that extra directory.
Our `-Isrc/libs/inq` flag hid the mismatch during local builds. Both installed
pkg-config and CMake consumers failed on `<bomd/propagate.hpp>`. The original
include spelling predates the port.

- [x] Aligned the port's public includes with the table above and removed
  `-Isrc/libs/inq`. The two top-level headers retained their original
  embedded test names. All 212 headers kept their tags and ordering.
  Rebuilt all six CPU programs and ran the embedded suite in a separate
  working directory. All 217 cases passed, with 3,005,261 assertions.
- [x] Warn when a public header needs a local `-I` flag to include another
  library header. Check one example per library with the consumer's flags.
  The INQ scratch build suggested `<inq/math/vector3.hpp>` in
  `parallel/deterministic_reduce.hpp`. The regression in `tests/cli/install.rs`
  covers `info`, `install`, quoted includes and producer-only guards.

**Package verification.** Existing CLI tests cover public option
macros, private flags, generated headers and relocated pkg-config and CMake
clients with dependencies in `src/thirdparty`.

- [x] Built and ran independent C++20 CPU clients with direct pkg-config
  flags and the native `inq::inq` target. INQ's `scripts/test-installed-inq.sh`
  exercises both. The support install supplies bundled headers and their
  licenses. Python uses the installed CMake target and imports outside the
  checkout. The clients needed no CUDA flags. NVCC also compiled the updated
  source umbrella header for SM 80 and the GPU MPI device-pointer test passed.
- [x] Reproduced two EasyPP discovery bugs with the INQ prefix. The standard
  `<assert.h>` pulled in a spurious `-lassert` alongside the real libassert
  CMake target. Deduplicating `-isystem` separately from its argument left
  a bare directory in Clang's command line. Both have regression coverage.
- [x] EasyPP now finds libassert's CMake target under `pkg_config_prefix`.
  Removed INQ's `LIBRARY_PATH` override, which hid the OpenBLAS module.
  This also avoids passing a relative `-Lbuild_prefix/lib` to ELPA's libtool
  from another directory.

**Remaining packaging questions**

- [ ] Decide how to communicate the minimum C++ standard for ordinary public
  headers. A fixture using `std::span` exported its option macro in both
  formats. Neither advertised C++20. The Clang client needed `-std=c++20`.
- [ ] Check CMake's `PkgConfig::INQ` wrapper separately. It placed absolute
  shared libraries from `inq.pc` before the client object. With
  `--as-needed` the linker dropped libassert. A scratch Linux client linked
  and ran with `-l:libassert.so.2.2.1` and `-l:libcpptrace.so.1.0.4` in the
  same prefix. Check search order with duplicate filenames and other linkers
  before changing how EasyPP exports absolute libraries.
- [ ] Check the CMake package name in a renamed checkout. EasyPP takes the
  namespace from the project directory. A checkout named `gpu` exports
  `gpu::inq`, while INQ's Python binding expects `inq::inq`.

## 6. Select CUDA compilation for existing C++ files

- [x] Verify the compiler invocation separately. In a copy of
  `tests/fixtures/cuda`, renamed both library sources to `.cpp` and ran
  NVCC 13.5 via `easypp exec` with `-x cu`, relocatable device code,
  extended lambdas and relaxed constexpr. The host driver compiled the
  program, NVCC linked it and the executable reported CUDA runtime 13050.
  This smoke test did not launch a GPU kernel.
- [x] Add [`cuda_sources`](docs/hpc.md#cuda) to switches and choices. Tested
  CPU → CUDA → CPU with a library and a mixed-language executable. The tests
  cover Lmod discovery, device linking, frozen reports and CMake export.
- [x] Compare the port's `easypp/nvcc.py` with native NVCC on copies of
  `mpi_device_pointers.cpp` and a small program using INQ's `gpu/run.hpp`.
  Both compiled and linked. The native frozen rebuild reused both programs.
  Configured the Fortran support project with CMake and matched its SM 80
  target and `/usr/bin/g++` host compiler in EasyPP.
- [x] Retired `easypp/nvcc.py` and `easypp/cuda.env`. INQ selects
  `cuda_sources = ["src"]` and keeps the GPU-only test in `paths`.
  Built the CUDA support libraries, INQ and all six programs in a separate
  checkout for SM 80. The MPI device-pointer test and the first hydrogen
  calculation passed on an NVIDIA RTX A500 Laptop GPU. A repeat build
  reused the programs. INQ's generator still precludes `--frozen`.
- [x] Track NVCC environment changes when reusing builds and compiler caches.
  Switching `NVCC_PREPEND_FLAGS` from `-DRESULT=41` to `-DRESULT=42` previously
  returned 41. The regression in `tests/cli/cuda.rs` now gets 42.

## Regressions introduced by the INQ port

### High — installed CLI data lookup

- [x] The support install now configures pseudopod's own template and
  installs the data in `share/pseudopod`. Removed the checkout-relative
  fallback. The submodule is unchanged and `PSEUDOPOD_SHARE_PATH` still works.
- [x] Ran the first calculation in `src/tests/h.sh` from unrelated directories
  with the override unset. Both installed CPU and CUDA programs returned
  −0.502034943604 hartree, within the reference tolerance of 1e-5. All ten
  energy checks passed for each build.

### High — restore numerical library and compiler selection

The baseline used `find_package(LAPACK)`, selected MPI through CMake and
probed both OpenBLAS and MKL thread setters. The port hardcoded one stack.

- [ ] Keep the working GNU Fortran, Open MPI and OpenBLAS profile. Derive
  the exported link requirements from the selected compiler, MPI wrappers
  and BLAS provider. Probe the thread-control functions used by
  `src/libs/inq/input/environment.hpp`.
- [ ] Test MPICH and MKL independently against the working baseline. Run the
  ELPA test on two ranks and check that all libraries use the same MPI ABI.

`CMakeLists.txt` forces OpenBLAS and `src/libs/inq/inq_config.h` assumes its
thread setter exists. CMake discovers MPI and the Fortran compiler, but
`cmake/inq-fortran.pc.in` fixes `ompi-fort`, `-lopenblas` and `-lgfortran`.
The portability risk is confirmed by inspection. Alternative stacks remain untested.

### High — restore CI coverage lost when C++ moved out of CMake

- [ ] Update only the jobs in `.gitlab-ci.yml` and `.github/workflows/macos.yml`
  that depended on the removed CMake C++ targets and CTest registrations.
  Verify that the corresponding tests actually run under EasyPP.

### Medium — restore the CUDA memory option

- [x] INQ defaults to integrated memory. `--without integrated_memory` leaves
  `ENABLE_GPU_INTEGRATED_MEMORY` undefined. The installed `inq_config.h`
  also gates it on CUDA. The port's prefix test builds both modes with NVCC
  when available.
- [x] Ran a small GPU kernel using the installed config and INQ's
  `gpu::array`. CUDA reported device memory by default and managed memory
  with the switch off. Both returned 42. The full INQ calculation used
  the default mode.

### Low — Python instructions

- [x] Fixed the shell quoting and matched the compiler used by the CPU library.
  A GCC extension linked to the Clang archive failed to import because of a
  different mangled name for `to_real`. Rebuilding with Clang allowed the
  installed `pinq` package to import outside the repository.
