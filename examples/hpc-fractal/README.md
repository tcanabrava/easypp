# Mandelbrot with Open MPI, OpenMP, and CUDA

MPI divides the image into contiguous row ranges and gathers the result on
rank zero. Each rank computes escape iterations with a CUDA kernel and colors
its pixels with OpenMP. Rank zero writes a binary PPM image.

On Iris, submit from this directory after making easypp available on `PATH`.
Start with the compiler stack for the CUDA and Open MPI modules at your site.
With Lmod initialized and a compatible stack visible, easypp can discover
those modules and record its selections in `hpc.conf`.

```sh
module load compiler/GCC/13.2.0
sbatch --partition=gpu render.slurm 1600 1000 mandelbrot.ppm
```

The script requests two MPI ranks and two OpenMP threads per rank on one
node. Both ranks share the allocated GPU for this small smoke test. When a
rank sees several GPUs, it selects one by its rank on the node. Slurm controls
which GPUs each rank can see. Pass `--nodes=2 --ntasks=4` to `sbatch` to request
two nodes and four ranks, with one GPU reserved per node.

From within a GPU allocation, the equivalent launch is

```sh
OMP_NUM_THREADS=2 srun --mpi=pmix -n2 -c2 easypp run --release -j2 -- \
    1600 1000 mandelbrot.ppm
```

With no program arguments, the example writes a 1024 by 768 image to
`mandelbrot.ppm`. Width and height can each range from 1 to 8192, with at
least one image row per MPI rank. For a quick uneven split, render
`321 241 smoke.ppm` with two ranks.
