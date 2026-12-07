#pragma once

#include <span>

// Evolve independent periodic rows and return the maximum analytic error.
double diffuse_rows(std::span<double> field, int columns, int first_row, int total_rows);
