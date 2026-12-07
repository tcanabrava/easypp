# Mandelbrot with Open MPI, OpenMP, and CUDA

MPI divides the image into contiguous row ranges and gathers the result on
rank zero. Each rank computes escape iterations with a CUDA kernel and colors
its pixels with OpenMP. Rank zero writes a binary PPM image.

On Iris, make easypp available on `PATH`. Save these settings in `hpc.conf`
in this directory to request an interactive GPU allocation.

```toml
[slurm]
partition = "interactive"
qos = "debug"
constraint = "gpu"
gpus_per_node = 1
nodes = 1
tasks_per_node = 2
cpus_per_task = 2
time = "00:05:00"
```

Run from this directory on the login node or from an existing allocation.

```sh
easypp run --release -- 1600 1000 mandelbrot.ppm
```

The allocation provides two MPI ranks and two OpenMP threads per rank on one
node. easypp builds on one compute task and launches the executable across
the allocation. You can list the CUDA and Open MPI modules under `[lmod]` in
the same file. With Lmod initialized and a compatible stack visible, easypp
can discover those modules automatically.

Both ranks share the allocated GPU for this small smoke test. When a
rank sees several GPUs, it selects one by its rank on the node. Slurm controls
which GPUs each rank can see. Set `nodes = 2` in `hpc.conf` to request two
nodes and four ranks, with one GPU reserved per node.

With no program arguments, the example writes a 1024 by 768 image to
`mandelbrot.ppm`. Width and height can each range from 1 to 8192, with at
least one image row per MPI rank. For a quick uneven split, render
`321 241 smoke.ppm` with two ranks.
