#include "checkpoint/checkpoint.hpp"
#include "spectral/diffusion.hpp"

#include <charconv>
#include <cstdlib>
#include <exception>
#include <iostream>
#include <mpi.h>
#include <string_view>
#include <vector>

namespace {
bool dimension(std::string_view text, int& value)
{
    const auto end = text.data() + text.size();
    const auto [parsed, error] = std::from_chars(text.data(), end, value);
    return error == std::errc{} && parsed == end && value >= 1 && value <= 4096;
}

int solve(int rank, int ranks, int rows, int columns, const char* output)
{
    const auto first_row = [&](int worker) { return worker * rows / ranks; };
    const int first = first_row(rank);
    const int count = first_row(rank + 1) - first;
    std::vector<double> local(count * columns);
    const double local_error = diffuse_rows(local, columns, first, rows);
    double max_error = 0;
    MPI_Allreduce(&local_error, &max_error, 1, MPI_DOUBLE, MPI_MAX, MPI_COMM_WORLD);
    if (max_error > 1e-10) {
        if (rank == 0) {
            std::cerr << "Analytic check failed with max error " << max_error << '\n';
        }
        return 1;
    }

    std::vector<int> counts(ranks);
    std::vector<int> offsets(ranks);
    for (int worker = 0; worker < ranks; ++worker) {
        offsets[worker] = first_row(worker) * columns;
        counts[worker] = (first_row(worker + 1) - first_row(worker)) * columns;
    }
    std::vector<double> field(rank == 0 ? rows * columns : 0);
    MPI_Gatherv(local.data(), counts[rank], MPI_DOUBLE, field.data(), counts.data(),
                offsets.data(), MPI_DOUBLE, 0, MPI_COMM_WORLD);
    if (rank == 0) {
        const auto digest = write_checkpoint(output, rows, columns, field);
        std::cout << rows << 'x' << columns << " grid on " << ranks
                  << " MPI ranks, max error " << max_error << ", xxh64 " << std::hex
                  << digest << ", wrote " << output << '\n';
    }
    return 0;
}
} // namespace

int main(int argc, char** argv)
{
    MPI_Init(&argc, &argv);
    int rank = 0;
    int ranks = 0;
    MPI_Comm_rank(MPI_COMM_WORLD, &rank);
    MPI_Comm_size(MPI_COMM_WORLD, &ranks);

    int rows = 103;
    int columns = 257;
    const bool valid = argc <= 4 && (argc < 2 || dimension(argv[1], rows))
        && (argc < 3 || dimension(argv[2], columns)) && rows >= ranks && columns >= 8;
    if (!valid) {
        if (rank == 0) {
            std::cerr << "Usage: spectral [rows [columns [checkpoint.h5]]]\n"
                         "Use one or more rows per rank and at least eight columns, "
                         "with at most 4096 rows or columns.\n";
        }
        MPI_Finalize();
        return 2;
    }

    try {
        const int result = solve(rank, ranks, rows, columns, argc == 4 ? argv[3] : "heat.h5");
        MPI_Finalize();
        return result;
    } catch (const std::exception& error) {
        std::cerr << "Rank " << rank << ": " << error.what() << '\n';
        MPI_Abort(MPI_COMM_WORLD, 1);
        return EXIT_FAILURE;
    }
}
