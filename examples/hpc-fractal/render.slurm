#!/bin/bash --login
#SBATCH --job-name=easypp-fractal
#SBATCH --nodes=1
#SBATCH --ntasks=2
#SBATCH --cpus-per-task=2
#SBATCH --gres=gpu:1
#SBATCH --time=00:05:00

set -euo pipefail
cd "$SLURM_SUBMIT_DIR"
export OMP_NUM_THREADS=${SLURM_CPUS_PER_TASK:-1}
srun --mpi=pmix --kill-on-bad-exit=1 easypp run --release -j "$OMP_NUM_THREADS" -- "$@"
