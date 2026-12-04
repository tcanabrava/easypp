#pragma once

// Returns a CUDA error string on failure.
const char *mandelbrot(int width, int height, int first_row, int rows,
                       int local_rank, int max_iterations, int *iterations);
