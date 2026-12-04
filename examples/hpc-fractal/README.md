# Mandelbrot with Open MPI, OpenMP, and CUDA

MPI divides the image into contiguous row ranges and gathers the result on
rank zero. Each rank computes escape iterations with a CUDA kernel and colors
its pixels with OpenMP. Rank zero writes a binary PPM image.

On Iris, run from this directory after making easypp available on `PATH`.
Request an interactive GPU allocation and then launch the program.

```sh
salloc --partition=interactive --qos=debug --constraint=gpu --gres=gpu:1 \
    --nodes=1 --ntasks=2 --cpus-per-task=2 --time=00:05:00
easypp run --release -j2 -- 1600 1000 mandelbrot.ppm
```

The allocation provides two MPI ranks and two OpenMP threads per rank on one
node. easypp generates `run.slurm` on the first run and reuses it on later
runs. With Lmod initialized and a compatible stack visible, it can also
discover the CUDA and Open MPI modules and record them in `hpc.conf`.

Both ranks share the allocated GPU for this small smoke test. When a
rank sees several GPUs, it selects one by its rank on the node. Slurm controls
which GPUs each rank can see. Pass `--nodes=2 --ntasks=4` to `salloc` to request
two nodes and four ranks, with one GPU reserved per node.

With no program arguments, the example writes a 1024 by 768 image to
`mandelbrot.ppm`. Width and height can each range from 1 to 8192, with at
least one image row per MPI rank. For a quick uneven split, render
`321 241 smoke.ppm` with two ranks.
