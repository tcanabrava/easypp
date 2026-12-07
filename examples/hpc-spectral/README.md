# Spectral heat diffusion with an HDF5 checkpoint

The program evolves a batch of periodic one-dimensional temperature profiles.
Each MPI rank owns a block of rows. FFTW transforms each row, applies the
heat equation's decay to the frequency coefficients, and transforms the row
back. The ranks check the result against the exact solution and gather the
rows on rank zero. Rank zero writes the HDF5 dataset and stores an xxHash
checksum of its little-endian samples as the `xxh64` attribute.

The project has one executable and two internal libraries. The executable
uses MPI, the spectral library uses FFTW, and the checkpoint library uses
HDF5 and xxHash. easypp discovers their headers and link flags from the
active environment. The checkpoint uses serial HDF5 I/O on rank zero, so
the example works with both serial and MPI-enabled HDF5.

## Run on ULHPC

Inside a Slurm allocation, run `easypp run --release -- 103 257 heat.h5`.
Easypp can discover the visible FFTW and HDF5 modules and provision xxHash
through EasyBuild if the compatible recipe is unique and its dependencies are
installed. It records the choices in `hpc.conf`. Use the following profile
to request a Slurm allocation from a login node or pin module versions.

For the `2023b` stack, save the following as `hpc.conf` in this directory.

```toml
[lmod]
modules = [
  "toolchain/gompi/2023b",
  "numlib/FFTW/3.3.10-GCC-13.2.0",
  "data/HDF5/1.14.3-gompi-2023b",
  "tools/xxHash/0.8.2-GCCcore-13.2.0",
]

[easybuild]
recipes = ["xxHash-0.8.2-GCCcore-13.2.0.eb"]

[slurm]
partition = "interactive"
qos = "debug"
nodes = 2
tasks_per_node = 2
cpus_per_task = 2
time = "00:15:00"
```

With the site's EasyBuild available in the compute environment, run:

```sh
easypp run --release -- 103 257 heat.h5
```

Lmod loads FFTW and HDF5 from the site stack. If the requested xxHash module
is missing, easypp runs the listed EasyBuild recipe in `EASYBUILD_PREFIX`
(default `~/.local/easybuild`). Subsequent runs reuse the module. The
module name in this example uses the site's categorized naming scheme.
[ULHPC EasyBuild documentation](https://hpc-docs.uni.lu/environment/easybuild/)

The output reports the rank count, maximum analytic error, and checksum.
Use `h5dump -H heat.h5` to inspect the `temperature` dataset and its
checksum attribute.

## Run locally

Install the MPI, FFTW, HDF5, and xxHash development libraries and run without
`hpc.conf` for one rank. To test multiple ranks outside Slurm, run
`easypp build --release` followed by
`mpirun -n 4 ./build/release/bin/spectral 103 257 heat.h5`.
