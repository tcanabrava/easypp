# Estimating pi with MPI

Each rank evaluates a share of the midpoint samples for the integral of
`4 / (1 + x²)` from zero to one. Rank zero combines the partial sums with
`MPI_Reduce` and checks the result against `std::numbers::pi`. This is a
small first example for checking that MPI compiles, links, and launches.

On a machine with MPI development files, run a single rank with
`easypp run --release`. Inside a Slurm allocation, the same command uses
the allocated task count. On a Slurm login node, save this as `hpc.conf`
to request four tasks on one node.

```toml
[slurm]
tasks_per_node = 4
time = "00:02:00"
```

Add your site's partition or QoS if required. To try multiple ranks locally
with an MPI launcher, use these commands.

```sh
easypp build --release
mpirun -n 4 ./build/release/bin/pi
```
