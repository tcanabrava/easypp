#include <algorithm>
#include <charconv>
#include <cmath>
#include <iostream>
#include <mpi.h>
#include <numbers>
#include <string_view>
#include <vector>

namespace {
bool parse_integer(std::string_view text, int& value, int minimum, int maximum)
{
    const auto end = text.data() + text.size();
    const auto [parsed, error] = std::from_chars(text.data(), end, value);
    return error == std::errc{} && parsed == end && value >= minimum && value <= maximum;
}

double diffuse(int cells, int steps, int rank, int ranks)
{
    // Give each rank a contiguous block, distributing the remainder first.
    const int base = cells / ranks;
    const int remainder = cells % ranks;
    const int count = base + (rank < remainder);
    const int first = rank * base + std::min(rank, remainder) + 1;
    const int left = rank == 0 ? MPI_PROC_NULL : rank - 1;
    const int right = rank == ranks - 1 ? MPI_PROC_NULL : rank + 1;

    // Indices 0 and count+1 hold the two neighboring cells (the halo).
    std::vector<double> current(count + 2, 0.0);
    std::vector<double> next(count + 2, 0.0);
    const double angle = std::numbers::pi / (cells + 1);
    for (int i = 1; i <= count; ++i) {
        current[i] = std::sin((first + i - 1) * angle);
    }

    for (int step = 0; step < steps; ++step) {
        MPI_Sendrecv(&current[1], 1, MPI_DOUBLE, left, 0, &current[count + 1], 1,
                     MPI_DOUBLE, right, 0, MPI_COMM_WORLD, MPI_STATUS_IGNORE);
        MPI_Sendrecv(&current[count], 1, MPI_DOUBLE, right, 1, &current[0], 1,
                     MPI_DOUBLE, left, 1, MPI_COMM_WORLD, MPI_STATUS_IGNORE);
        for (int i = 1; i <= count; ++i) {
            next[i] = 0.25 * current[i - 1] + 0.5 * current[i] + 0.25 * current[i + 1];
        }
        current.swap(next);
    }

    // The initial sine wave is an eigenvector of this discrete stencil.
    const double amplitude = std::pow(0.5 + 0.5 * std::cos(angle), steps);
    double local_error = 0.0;
    for (int i = 1; i <= count; ++i) {
        const double expected = amplitude * std::sin((first + i - 1) * angle);
        local_error = std::max(local_error, std::abs(current[i] - expected));
    }
    double global_error = 0.0;
    MPI_Allreduce(&local_error, &global_error, 1, MPI_DOUBLE, MPI_MAX, MPI_COMM_WORLD);
    return global_error;
}
} // namespace

int main(int argc, char** argv)
{
    MPI_Init(&argc, &argv);
    int rank = 0;
    int ranks = 0;
    MPI_Comm_rank(MPI_COMM_WORLD, &rank);
    MPI_Comm_size(MPI_COMM_WORLD, &ranks);

    int cells = 1027;
    int steps = 100;
    const bool valid = argc <= 3
        && (argc < 2 || parse_integer(argv[1], cells, 1, 1'000'000))
        && (argc < 3 || parse_integer(argv[2], steps, 0, 100'000))
        && cells >= ranks;
    if (!valid) {
        if (rank == 0) {
            std::cerr << "Usage: stencil [cells [steps]]\n"
                      << "Use at least one cell per MPI rank, up to 1000000 cells "
                         "and 100000 steps.\n";
        }
        MPI_Finalize();
        return 2;
    }

    const double error = diffuse(cells, steps, rank, ranks);
    if (rank == 0) {
        std::cout << cells << " cells, " << steps << " steps on " << ranks
                  << " MPI ranks, max error " << error << '\n';
    }
    MPI_Finalize();
    return error < 1e-9 ? 0 : 1;
}
