#include "fractal/mandelbrot.hpp"

#include <charconv>
#include <cstdlib>
#include <exception>
#include <fstream>
#include <iostream>
#include <mpi.h>
#include <omp.h>
#include <string_view>
#include <vector>

namespace {
constexpr int max_iterations = 600;

bool dimension(std::string_view text, int& value)
{
    const auto end = text.data() + text.size();
    const auto [parsed, error] = std::from_chars(text.data(), end, value);
    return error == std::errc{} && parsed == end && value >= 1 && value <= 8192;
}

[[noreturn]] void fail(int rank, std::string_view message)
{
    std::cerr << "Rank " << rank << " failed: " << message << '\n';
    MPI_Abort(MPI_COMM_WORLD, 1);
    std::exit(1);
}

int render(int rank, int ranks, int width, int height, const char* filename)
{
    MPI_Comm node;
    MPI_Comm_split_type(MPI_COMM_WORLD, MPI_COMM_TYPE_SHARED, rank, MPI_INFO_NULL, &node);
    int local_rank = 0;
    MPI_Comm_rank(node, &local_rank);
    MPI_Comm_free(&node);

    const auto first_row = [&](int worker) { return worker * height / ranks; };
    const int rows = first_row(rank + 1) - first_row(rank);
    std::vector<int> iterations(rows * width);
    const char* error = mandelbrot(width, height, first_row(rank), rows, local_rank,
                                  max_iterations, iterations.data());
    if (error) {
        fail(rank, error);
    }

    const int pixels = rows * width;
    std::vector<unsigned char> colors(pixels * 3);
    int threads = 0;
#pragma omp parallel
    {
#pragma omp single
        { threads = omp_get_num_threads(); }
#pragma omp for
        for (int i = 0; i < pixels; ++i) {
            const int step = iterations[i];
            if (step < max_iterations) {
                colors[3 * i] = (step * 5) % 256;
                colors[3 * i + 1] = (step * 9) % 256;
                colors[3 * i + 2] = (step * 13) % 256;
            }
        }
    }

    std::vector<unsigned char> image;
    std::vector<int> sizes;
    std::vector<int> offsets;
    if (rank == 0) {
        image.resize(width * height * 3);
        for (int worker = 0; worker < ranks; ++worker) {
            sizes.push_back((first_row(worker + 1) - first_row(worker)) * width * 3);
            offsets.push_back(first_row(worker) * width * 3);
        }
    }
    MPI_Gatherv(colors.data(), pixels * 3, MPI_UNSIGNED_CHAR, image.data(), sizes.data(),
                offsets.data(), MPI_UNSIGNED_CHAR, 0, MPI_COMM_WORLD);
    int total_threads = 0;
    MPI_Reduce(&threads, &total_threads, 1, MPI_INT, MPI_SUM, 0, MPI_COMM_WORLD);

    int status = 0;
    if (rank == 0) {
        std::ofstream output(filename, std::ios::binary);
        output << "P6\n" << width << ' ' << height << "\n255\n";
        output.write(reinterpret_cast<const char*>(image.data()), image.size());
        output.close();
        if (output) {
            std::cout << "Wrote " << filename << " with " << ranks << " MPI ranks and "
                      << total_threads << " OpenMP threads total\n";
        } else {
            std::cerr << "Cannot write " << filename << '\n';
            status = 1;
        }
    }
    MPI_Bcast(&status, 1, MPI_INT, 0, MPI_COMM_WORLD);
    return status;
}
}

int main(int argc, char** argv)
{
    int provided = 0;
    if (MPI_Init_thread(&argc, &argv, MPI_THREAD_FUNNELED, &provided) != MPI_SUCCESS) {
        return 1;
    }
    int rank = 0;
    int ranks = 0;
    MPI_Comm_rank(MPI_COMM_WORLD, &rank);
    MPI_Comm_size(MPI_COMM_WORLD, &ranks);
    if (provided < MPI_THREAD_FUNNELED) {
        fail(rank, "MPI does not support MPI_THREAD_FUNNELED");
    }

    int width = 1024;
    int height = 768;
    const bool valid = argc == 1
        || (argc == 4 && dimension(argv[1], width) && dimension(argv[2], height));
    if (!valid || ranks > height) {
        if (rank == 0) {
            std::cerr << "Usage: fractal [WIDTH HEIGHT OUTPUT.ppm]\n"
                      << "Dimensions must be 1–8192 with at least one row per rank.\n";
        }
        MPI_Finalize();
        return 2;
    }

    int result = 1;
    try {
        result = render(rank, ranks, width, height, argc == 4 ? argv[3] : "mandelbrot.ppm");
    } catch (const std::exception& error) {
        fail(rank, error.what());
    }
    MPI_Finalize();
    return result;
}
