# One-dimensional heat diffusion with MPI

Each rank owns a contiguous part of a line with fixed zero-temperature
endpoints. Before each time step, ranks exchange their edge cells with their
neighbors using `MPI_Sendrecv`. Two extra cells per rank hold the received
values. Each rank computes its next time step from the same previous state.

The starting temperature is a sine wave, whose decay under the discrete
update is known. The program uses `MPI_Allreduce` to report the largest
error over all cells and returns a failure if it exceeds the tolerance.

From a Slurm allocation with MPI development files available, run

```sh
easypp run --release -- 103 200
```

The arguments are the number of interior cells and time steps. With four
ranks, 103 cells exercise uneven partitioning. The defaults are 1027 cells
and 100 steps. For a login-node run, use the same `hpc.conf` resource
settings as the [pi example](../hpc-pi). For local testing, build with
`easypp build --release` and launch with
`mpirun -n 4 ./build/release/bin/stencil 103 200`.

See the [Open MPI reference for MPI_Sendrecv](https://docs.open-mpi.org/en/main/man-openmpi/man3/MPI_Sendrecv.3.html)
for the combined send and receive operation.
