#!/bin/bash
# easypp passes the launch mode followed by the command and its arguments.
set -euo pipefail

mode=$1
shift
cpus=${SLURM_CPUS_PER_TASK:-1}
export OMP_NUM_THREADS=${OMP_NUM_THREADS:-$cpus}
options=(--kill-on-bad-exit=1 --cpus-per-task="$cpus")
if [[ $mode == mpi ]]; then
    options+=(--ntasks="${SLURM_NTASKS:-1}" --mpi="${SLURM_MPI_TYPE:-pmix}")
else
    options+=(--nodes=1 --ntasks=1)
fi

# Access nodes can expose Slurm while the module initialization lives on
# the compute nodes. Preserve an initialized environment when available.
if [[ -z ${LMOD_CMD:-} ]]; then
    set -- bash --login -c 'exec "$@"' easypp-slurm "$@"
fi
exec srun "${options[@]}" "$@"
