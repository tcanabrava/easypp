# How easypp compares with other tools

[Documentation index](README.md)

easypp asks for less typing than a build system because the folders already
say what to build. In exchange you use its folder layout. This page shows
what that trade looked like on the same small projects and on five existing
HPC codes, and where another tool is the better choice.

We counted lines, edits and messages. We have not timed people or run a
usability study, so the tables show how much each tool asks you to write
and what it tells you when something is wrong. The numbers come from
December 25, 2026 on Arch Linux with GNU Make 4.4.1, CMake 4.5.2, Meson
1.13.1, xmake 3.1.3 and a development version of easypp 0.1.0.

## A small C project

The project has a library that uses zlib, a program and a test, all in the
[easypp folder layout](getting-started.md#project-layout-and-commands). Each
build file is short and lists its sources by name. All five tools built and
ran the program and passed the test.

| What you do | easypp | Make | CMake | Meson | xmake |
|---|---|---|---|---|---|
| Describe the project | No build file | 13 lines | 12 lines | 6 lines | 17 lines |
| Use one more installed library | Include its header | Change 1 line | Change 3 lines | Change 1 line | Change 2 lines |
| Add a library, a program and a test | Create the files | Change 8 lines | Change 7 lines | Change 4 lines | Change 14 lines |
| Forget to update the build file | Does not apply | New files are ignored | New files are ignored | New files are ignored | New files are ignored |

Blank lines are not counted. "Ignored" means that the build and tests
reported success without compiling the new files. File patterns avoid part
of that work in Make, CMake and xmake.

### When something goes wrong

We made the same mistakes in every copy of the project, with each tool's
default settings.

| Mistake | easypp | Make, CMake, Meson and xmake |
|---|---|---|
| Include a header that is not installed | Compiler error, plus the command that finds its package | Compiler error |
| Leave out `main()` | Linker error, plus which files need a `main()` | Linker error |
| Declare a function and never define it | Linker error, plus the header that declares it | Linker error |
| Write past the end of an array | Stops with the file and line of the write | Stops with `stack smashing detected` |
| Keep `main.c` outside `src/bin` | Does not build it, and says where to move it | Builds it once the path is in the build file |

easypp finds the array error because Debug builds turn on
[sanitizers](build.md#tests-and-diagnostics). The other tools can do the same after you add the
compiler flags or, in Meson, `-Db_sanitize=address,undefined`.

### Choose another tool when

- **Your sources have their own layout.** easypp needs `src/bin`, `src/libs`
  and `src/tests`. The other tools accept any folders.
- **You need Windows or macOS in production.** easypp supports Linux. Its
  macOS and Windows support is [experimental](development.md#experimental-macos-and-windows-support).
- **The build has many options or custom steps.** easypp has a small
  [configuration file](build.md#source-selection-and-compiler-flags) and runs
  one [project generator](build.md#project-specific-generators) at most.
- **Your editor or your users expect CMake.** Editors, package managers and
  other projects know CMake far better than easypp.
- **You want years of answers online.** easypp is new and has not reached 1.0.

You can change your mind later. `easypp export-cmake` writes CMake files for
the same project, and they work without easypp.

## On a cluster

The tools below do different jobs, and many sites combine them. CMake builds
a project. Spack and EasyBuild install software for a site. easypp builds
and launches your own project with the modules the site already has.

| What you need | easypp | CMake and a job script | Spack | EasyBuild |
|---|---|---|---|---|
| Describe how your code builds | Folder layout | `CMakeLists.txt` | `package.py`, plus the project's build system | Easyconfig, plus the project's build system |
| Find the module for a header | Searches Lmod and checks each candidate with the compiler | You load the modules | Uses its own installations | You list the dependencies |
| Install a missing library | Asks EasyBuild when only one recipe fits, or installs the Conan, vcpkg or Spack packages you list | You or the site | Builds it, or downloads a binary | Builds it |
| Turn on optional GPU or I/O code | Set its macro in a [compile rule](build.md#source-selection-and-compiler-flags) | An option you write in `CMakeLists.txt` | Variants | Configure options in the easyconfig |
| Run an MPI program under Slurm | `easypp run`, or `easypp jobs submit` to queue it | You write the job script | Outside its scope | Outside its scope |
| Use a scheduler other than Slurm | Not supported | Any scheduler | Does not depend on one | Can submit its builds to Slurm and others |
| Run tests through ReFrame | `easypp test --backend reframe` | You write the checks | You write the checks | You write the checks |
| Record what a build used | `--report`, and `--frozen` compares a later build with it | You save it yourself | `spack.lock` | Installed easyconfig and logs |
| Keep many compiler and MPI combinations | One [environment](build.md#project-environments) at a time | One build folder each | Its main strength | Toolchains |
| Offer your project to the whole site | [Writes a Spack or EasyBuild recipe](hpc.md#recipes-for-easybuild-and-spack) | `cmake --install` | Its purpose | Its purpose |
| Ready-made packages | None of its own | None | Thousands | Thousands |

We have used easypp on two clusters, Aion and Iris at the University of
Luxembourg. Both have Lmod, Slurm and EasyBuild modules. Expect rough edges
on a site that is set up differently.

### The same MPI program both ways

We built the [spectral heat diffusion example](https://github.com/tcanabrava/easypp-examples/tree/main/hpc/mpi/hpc-spectral)
on Aion. It has one program and two libraries, and uses MPI, FFTW, HDF5 and
xxHash.

| | easypp | CMake and a job script |
|---|---|---|
| Build description | None | 16 lines |
| Job script | None inside an allocation | 8 lines |
| Modules you name | The toolchain | The toolchain, CMake, FFTW, HDF5 and xxHash |
| Command | `easypp run --release` | `sbatch job.sh` |

Both ran on two MPI ranks and printed the same checksum. The xxHash module
was already installed. easypp needs a
[`[environment.hpc.slurm]` section](hpc.md#hpc-module-environments) when it
has to request nodes itself.

### Existing HPC codes

We also moved five published C++ codes into the easypp layout and built them
with MPI. No C++ source needed an edit. The first number is our whole
`easypp.conf`. The second counts the makefiles that the project's own build
used for the same configuration, without helper scripts. Blank lines and
comments are not counted.

| Code | Source files | easypp | Its own makefiles | Results compared with its own build |
|---|---|---|---|---|
| [LULESH](https://github.com/LLNL/LULESH) | 5 | 3 lines | 29 lines | Same iterations and final energy on 8 ranks |
| [miniFE](https://github.com/Mantevo/miniFE) | 7 | 3 lines | 45 lines | Same residual |
| [HPCG](https://github.com/hpcg-benchmark/hpcg) | 40 | 3 lines | 43 lines | Both valid, residuals agree to 4 digits |
| [Quicksilver](https://github.com/LLNL/Quicksilver) | 40 | 4 lines | 75 lines | Same particle counts |
| [LAMMPS](https://github.com/lammps/lammps) | 534 | 3 lines | 555 lines | Same energies in `lj`, `eam` and `chain` |

Much of the upstream text answers questions that easypp answers by itself:
where MPI is, what the compiler is called and how it spells the OpenMP flag.
HPCG, for example, ships 11 setup files that mostly combine a compiler with
MPI, OpenMP or neither.

The rest are choices that no tool can make for you, and our `easypp.conf` files
leave them out. They select GPU versions and optional packages, tune the code for
one processor, or trade exact results for speed. LAMMPS has many of these, and its
developers now prefer its much larger CMake build.

What the move showed:

- **You have to move the files.** LAMMPS became a library in
  `src/libs/lammps` and a program in `src/bin`. Its Make build writes some headers and
  source files, and miniFE and Quicksilver need generated headers. We copied these
  files from the upstream build. A
  [project generator](build.md#project-specific-generators) could write them.
- **Old code needs `-w`.** easypp treats many warnings as errors, which stops
  LULESH, for example. We turned warnings off for all five codes.
- **Speed is similar.** On a laptop, LULESH, miniFE, HPCG and LAMMPS ran about as
  fast from both builds. Repeated runs varied more than the builds differed.
  easypp used Clang with `-O2`, and the Make builds used GCC with `-O3`.
- **One toolchain module was enough on the cluster.** After `module purge` we loaded one
  toolchain and set `CC` and `CXX`. All five then built and ran on 8 ranks on Aion with
  GCC 13.2 and Open MPI, and with Intel's compiler and MPI from 2023 and 2025.
  LAMMPS needed `-std=c++17` for Intel's 2023 compiler, and we kept it for 2025.
- **Quicksilver needs a flag for current compilers.** It lacks an include, in its own
  build as well. `-include cstdint` in the compile rule replaces a source edit.
- **Sharing works for a large code.** The EasyBuild recipe that easypp wrote for LAMMPS
  installed on Aion without edits. Its exported CMake project also builds.

Three more codes cover Kokkos, parallel HDF5 and CUDA. Each needed a three-line
`easypp.conf` and no source edits.

| Code | Uses | What we checked |
|---|---|---|
| [miniMD](https://github.com/Mantevo/miniMD) | MPI and [Kokkos](https://github.com/kokkos/kokkos) 4.5 with OpenMP | Same energies as its own build, on Arch Linux |
| [h5bench](https://github.com/hpc-io/h5bench) | MPI and parallel HDF5 | Same HDF5 and MPI libraries and same file size as its own build, on 8 ranks on Aion |
| [BabelStream](https://github.com/UoB-HPC/BabelStream) | CUDA | Runs on an NVIDIA V100 on Iris and on a laptop GPU |

For h5bench, easypp loaded the HDF5 module by itself. miniMD needs
`CMAKE_PREFIX_PATH` to point at Kokkos, as its own CMake build does.

Two codes also ran on a V100 on Iris. Quicksilver gives the same particle counts as its
own GPU build on one and two ranks, after we renamed its files to `.cu`. miniMD with
[Kokkos for CUDA](hpc.md#kokkos-on-a-gpu) gives the same energies and runs as fast as its
own build on one rank. On two ranks both builds failed inside MPI.

We have not built the GPU versions of the other four codes or tried the Cray compilers. NVIDIA's `nvc++` 24.11
[does not work](hpc.md#cuda) as the compiler for C and C++ files.
If you depend on many combinations of optional packages, or want to follow
upstream releases, keep the project's own build. The
[porting steps](hpc.md#moving-an-existing-code-to-easypp) show how to try easypp on yours.

When the program is ready for other people on the cluster, let easypp
[write the recipe](hpc.md#recipes-for-easybuild-and-spack) and hand it to
the people who run the site.
