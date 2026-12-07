#include <cmath>
#include <iomanip>
#include <iostream>
#include <mpi.h>
#include <numbers>

int main(int argc, char** argv)
{
    MPI_Init(&argc, &argv);
    int rank = 0;
    int ranks = 0;
    MPI_Comm_rank(MPI_COMM_WORLD, &rank);
    MPI_Comm_size(MPI_COMM_WORLD, &ranks);

    // Integrate 4/(1+x*x) over [0, 1] using the midpoint rule.
    constexpr int samples = 1'000'000;
    constexpr double width = 1.0 / samples;
    double local = 0.0;
    for (int i = rank; i < samples; i += ranks) {
        const double x = (i + 0.5) * width;
        local += 4.0 / (1.0 + x * x);
    }

    double sum = 0.0;
    MPI_Reduce(&local, &sum, 1, MPI_DOUBLE, MPI_SUM, 0, MPI_COMM_WORLD);
    int result = 0;
    if (rank == 0) {
        const double pi = sum * width;
        const double error = std::abs(pi - std::numbers::pi);
        std::cout << std::setprecision(15) << "pi = " << pi << " on " << ranks
                  << " MPI ranks (absolute error " << error << ")\n";
        result = error < 1e-10 ? 0 : 1;
    }
    MPI_Bcast(&result, 1, MPI_INT, 0, MPI_COMM_WORLD);
    MPI_Finalize();
    return result;
}
