#include "mandelbrot.hpp"

#include <cuda_runtime.h>

namespace {
__global__ void calculate(int width, int height, int first_row, int count,
                          int max_iterations, int *iterations)
{
    const int index = blockIdx.x * blockDim.x + threadIdx.x;
    if (index >= count) {
        return;
    }

    const double scale = 3.2 / width;
    const double real = (index % width + 0.5 - width / 2.0) * scale - 0.65;
    const double imaginary = (first_row + index / width + 0.5 - height / 2.0) * scale;
    double x = 0.0;
    double y = 0.0;
    int step = 0;
    while (step < max_iterations && x * x + y * y <= 4.0) {
        const double next_x = x * x - y * y + real;
        y = 2.0 * x * y + imaginary;
        x = next_x;
        ++step;
    }
    iterations[index] = step;
}
}

const char *mandelbrot(int width, int height, int first_row, int rows,
                       int local_rank, int max_iterations, int *iterations)
{
    int devices = 0;
    auto error = cudaGetDeviceCount(&devices);
    if (error != cudaSuccess) {
        return cudaGetErrorString(error);
    }
    if (devices == 0) {
        return "no CUDA device is visible to this rank";
    }
    error = cudaSetDevice(local_rank % devices);
    if (error != cudaSuccess) {
        return cudaGetErrorString(error);
    }

    const int count = width * rows;
    const auto bytes = static_cast<std::size_t>(count) * sizeof(int);
    int *device_output = nullptr;
    error = cudaMalloc(&device_output, bytes);
    if (error != cudaSuccess) {
        return cudaGetErrorString(error);
    }
    constexpr int block_size = 256;
    calculate<<<(count + block_size - 1) / block_size, block_size>>>(
        width, height, first_row, count, max_iterations, device_output);
    error = cudaGetLastError();
    if (error == cudaSuccess) {
        error = cudaMemcpy(iterations, device_output, bytes, cudaMemcpyDeviceToHost);
    }
    const auto freed = cudaFree(device_output);
    if (error == cudaSuccess) {
        error = freed;
    }
    return error == cudaSuccess ? nullptr : cudaGetErrorString(error);
}
