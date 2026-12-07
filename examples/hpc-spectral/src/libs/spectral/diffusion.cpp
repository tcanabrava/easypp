#include "spectral/diffusion.hpp"

#include <algorithm>
#include <cmath>
#include <fftw3.h>
#include <memory>
#include <numbers>
#include <stdexcept>

double diffuse_rows(std::span<double> field, int columns, int first_row, int total_rows)
{
    constexpr double time = 0.03;
    const auto release = [](auto* pointer) { fftw_free(pointer); };
    std::unique_ptr<double[], decltype(release)> samples(fftw_alloc_real(columns), release);
    std::unique_ptr<fftw_complex[], decltype(release)> spectrum(
        fftw_alloc_complex(columns / 2 + 1), release);
    if (!samples || !spectrum) {
        throw std::runtime_error("cannot allocate FFTW buffers");
    }
    const std::unique_ptr<fftw_plan_s, decltype(&fftw_destroy_plan)> forward(
        fftw_plan_dft_r2c_1d(columns, samples.get(), spectrum.get(), FFTW_ESTIMATE),
        fftw_destroy_plan);
    const std::unique_ptr<fftw_plan_s, decltype(&fftw_destroy_plan)> inverse(
        fftw_plan_dft_c2r_1d(columns, spectrum.get(), samples.get(), FFTW_ESTIMATE),
        fftw_destroy_plan);
    if (!forward || !inverse) {
        throw std::runtime_error("cannot plan FFTW transforms");
    }

    double error = 0.0;
    for (std::size_t offset = 0; offset < field.size(); offset += columns) {
        const double amplitude = 1.0 + (first_row + offset / columns) / double(total_rows);
        for (int x = 0; x < columns; ++x) {
            const double angle = 2.0 * std::numbers::pi * x / columns;
            samples[x] = amplitude * std::sin(angle) + 0.25 * std::cos(3 * angle);
        }
        fftw_execute(forward.get());
        for (int k = 0; k <= columns / 2; ++k) {
            const double decay = std::exp(-time * k * k);
            spectrum[k][0] *= decay;
            spectrum[k][1] *= decay;
        }
        fftw_execute(inverse.get());
        for (int x = 0; x < columns; ++x) {
            const double angle = 2.0 * std::numbers::pi * x / columns;
            const double expected =
                amplitude * std::exp(-time) * std::sin(angle)
                + 0.25 * std::exp(-9 * time) * std::cos(3 * angle);
            field[offset + x] = samples[x] / columns;
            error = std::max(error, std::abs(field[offset + x] - expected));
        }
    }
    return error;
}
