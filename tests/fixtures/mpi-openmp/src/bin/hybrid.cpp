#include <iostream>
#include <mpi.h>
#include <omp.h>

int main(int argc, char **argv)
{
    int provided = 0;
    MPI_Init_thread(&argc, &argv, MPI_THREAD_FUNNELED, &provided);
    int rank = 0;
    int ranks = 0;
    MPI_Comm_rank(MPI_COMM_WORLD, &rank);
    MPI_Comm_size(MPI_COMM_WORLD, &ranks);

    int threads = 0;
#pragma omp parallel reduction(+ : threads)
    { threads += 1; }

    int total = 0;
    MPI_Allreduce(&threads, &total, 1, MPI_INT, MPI_SUM, MPI_COMM_WORLD);
    if (rank == 0) {
        std::cout << ranks << " MPI ranks, " << total << " OpenMP threads total\n";
    }
    MPI_Finalize();
    return provided < MPI_THREAD_FUNNELED || total < ranks;
}
