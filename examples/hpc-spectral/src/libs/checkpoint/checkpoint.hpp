#pragma once

#include <cstdint>
#include <span>

std::uint64_t write_checkpoint(const char* path, int rows, int columns,
                               std::span<const double> field);
