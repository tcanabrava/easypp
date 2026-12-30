#include "device.h"
#include "answer.hpp"
#include <hip/hip_runtime.h>

// Compile a kernel without requiring a GPU at test time.
__global__ void store(int *out) { *out = answer; }

int value() { return answer; }
