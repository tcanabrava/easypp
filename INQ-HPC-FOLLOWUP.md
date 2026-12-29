# EasyPP follow-up from the INQ port

Initial review against EasyPP `e3196dc`. INQ uses a sourced Bash script to share
its environment with CMake and an opt-in `ulhpc` profile in `easypp.conf`.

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
- [ ] Recheck on Aion and Iris before dropping the shell workaround from INQ.
  The local scratch build used the existing CMake install with both
  `PKG_CONFIG_PATH` and `CMAKE_PREFIX_PATH` unset.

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
- [ ] Verify the `ulhpc` profile on Aion and Iris before replacing INQ's
  separate shell module setup. Keep the `EASYBUILD_ROBOT_PATHS` and
  `EASYBUILD_PREFIX` assignments when testing without the activation script.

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

- [ ] Align the port's header layout and includes with the table above.
  Remove `-Isrc/libs/inq` once they resolve through `src/libs/` alone.
- [x] Warn when a public header needs a local `-I` flag to include another
  library header. Check one example per library with the consumer's flags.
  The INQ scratch build suggested `<inq/math/vector3.hpp>` in
  `parallel/deterministic_reduce.hpp`. The regression in `tests/cli/install.rs`
  covers `info`, `install`, quoted includes and producer-only guards.

**Remaining packaging questions.** Existing CLI tests cover public option
macros, private flags, generated headers and relocated pkg-config and CMake
clients with dependencies in `src/thirdparty`.

- [ ] Decide how to communicate the minimum C++ standard for ordinary public
  headers. A fixture using `std::span` exported its option macro in both
  formats. Neither advertised C++20. The Clang client needed `-std=c++20`.
- [ ] Verify the actual INQ package outside the checkout with pkg-config
  and `inq::inq`. Adding the missing include root exposed `<gpu/run.hpp>`
  from `external_libs`. Check that the port supplies those dependencies and
  configuration headers. Verify CPU-only consumption without CUDA once the
  installed headers are usable.

## 6. Select CUDA compilation for existing C++ files

- [x] Verify the compiler invocation separately. In a copy of
  `tests/fixtures/cuda`, renamed both library sources to `.cpp` and ran
  NVCC 13.5 via `easypp exec` with `-x cu`, relocatable device code,
  extended lambdas and relaxed constexpr. The host driver compiled the
  program, NVCC linked it and the executable reported CUDA runtime 13050.
  This smoke test did not launch a GPU kernel.
- [ ] In **EasyPP**, let an option select CUDA for a set of `.cpp` files.
  Keep the CPU driver when the option is off. Apply the selection to
  dependency scanning, compilation, device linking, build reports and cache
  invalidation. Exercise CPU → CUDA → CPU in the same checkout.
- [ ] Test native language selection against the behavior of the port's
  `easypp/nvcc.py` wrapper. It adds `-x cu`, extended lambdas and relaxed
  constexpr, filters host warning flags and uses g++ for linking. Verify the
  architecture and host compiler agree with the Fortran build.

EasyPP already handles `.cu` sources. INQ's `--with cuda` selects macros and
the GPU test, while `easypp/cuda.env` still selects the compiler wrapper.

## Regressions introduced by the INQ port

### High — installed CLI data lookup

The baseline included `external_libs/pseudopod` in CMake. Its install rule
copied the data into `share/pseudopod` and its configuration header used
`CMAKE_INSTALL_PREFIX`. The port omitted that step.

- [ ] Restore data installation and lookup at the configured prefix through
  the port's packaging and configuration. Preserve `PSEUDOPOD_SHARE_PATH`
  overrides and leave the pseudopod submodule unchanged.
- [ ] Run the first hydrogen calculation in `src/tests/h.sh` from an unrelated
  directory with the variable unset.

The fresh CLI failed at `inq ions insert H` while opening `elements.dat`.
`easypp/include/pseudopod_config.h` supplies a checkout-relative fallback to
`external_libs/pseudopod/path.hpp`. With the absolute data directory set,
the total energy was −0.502034943604 hartree, within the test's 1e-5 tolerance.

### High — restore numerical library and compiler selection

The baseline used `find_package(LAPACK)`, selected MPI through CMake and
probed both OpenBLAS and MKL thread setters. The port hardcoded one stack.

- [ ] Keep the working GNU Fortran, Open MPI and OpenBLAS profile. Derive
  the exported link requirements from the selected compiler, MPI wrappers
  and BLAS provider. Probe the thread-control functions used by
  `src/libs/inq/input/environment.hpp`.
- [ ] Test MPICH and MKL independently against the working baseline. Run the
  ELPA test on two ranks and check that all libraries use the same MPI ABI.

`CMakeLists.txt` forces OpenBLAS and `easypp/include/inq_config.h` assumes its
thread setter exists. CMake discovers MPI and the Fortran compiler, but
`cmake/inq-fortran.pc.in` fixes `ompi-fort`, `-lopenblas` and `-lgfortran`.
The portability risk is confirmed by inspection. Alternative stacks remain untested.

### High — restore CI coverage lost when C++ moved out of CMake

- [ ] Update only the jobs in `.gitlab-ci.yml` and `.github/workflows/macos.yml`
  that depended on the removed CMake C++ targets and CTest registrations.
  Verify that the corresponding tests actually run under EasyPP.

### Medium — restore the CUDA memory option

- [ ] Use an existing EasyPP switch to restore the previous default-on
  `ENABLE_GPU_INTEGRATED_MEMORY` choice. Keep its effect scoped to CUDA.
  The off case must leave the macro undefined because the code uses
  `#ifdef`. Check the installed headers and test both modes on a GPU.

The original CMake option defaulted to on. The port lost the ability to turn
it off in `easypp/include/inq_config.h`. This changes allocator selection in
`external_libs/gpurun/include/gpu/array.hpp` and prefetch behavior in
`gpu/host.hpp`. No GPU failure was demonstrated.

### Low — Python instructions

- [ ] Fix the nested single quotes in the port's new README instructions. Both Bash
  and Zsh pass an invalid format expression to Python. Verify the import in a
  fresh shell. This replacement worked with the existing local installation.

```sh
pyver=$(python3 -c 'import sys; print("{}.{}".format(*sys.version_info))')
export PYTHONPATH="$PWD/build_prefix/lib/python$pyver/site-packages"
python3 -c 'import pinq'
```
