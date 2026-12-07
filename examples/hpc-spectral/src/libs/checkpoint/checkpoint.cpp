#include "checkpoint/checkpoint.hpp"

#include <bit>
#include <hdf5.h>
#include <stdexcept>
#include <vector>
#include <xxhash.h>

namespace {
class Handle {
public:
    Handle(hid_t id, herr_t (*close)(hid_t)) : id_(id), close_(close)
    {
        if (id_ < 0) {
            throw std::runtime_error("cannot create HDF5 object");
        }
    }

    Handle(const Handle&) = delete;
    Handle& operator=(const Handle&) = delete;
    ~Handle() { close_(id_); }
    hid_t id() const { return id_; }

private:
    hid_t id_;
    herr_t (*close_)(hid_t);
};

std::uint64_t checksum(std::span<const double> field)
{
    // Hash the same little-endian representation that is written to disk.
    if constexpr (std::endian::native == std::endian::little) {
        return XXH64(field.data(), field.size_bytes(), 0);
    }
    std::vector<std::uint64_t> little_endian;
    little_endian.reserve(field.size());
    for (const double value : field) {
        little_endian.push_back(std::byteswap(std::bit_cast<std::uint64_t>(value)));
    }
    return XXH64(little_endian.data(), field.size_bytes(), 0);
}
} // namespace

std::uint64_t write_checkpoint(const char* path, int rows, int columns,
                               std::span<const double> field)
{
    const hsize_t dimensions[] = {static_cast<hsize_t>(rows), static_cast<hsize_t>(columns)};
    const Handle file(H5Fcreate(path, H5F_ACC_TRUNC, H5P_DEFAULT, H5P_DEFAULT), H5Fclose);
    const Handle space(H5Screate_simple(2, dimensions, nullptr), H5Sclose);
    const Handle dataset(H5Dcreate2(file.id(), "temperature", H5T_IEEE_F64LE, space.id(),
                                    H5P_DEFAULT, H5P_DEFAULT, H5P_DEFAULT), H5Dclose);
    const Handle scalar(H5Screate(H5S_SCALAR), H5Sclose);
    const Handle attribute(H5Acreate2(dataset.id(), "xxh64", H5T_STD_U64LE, scalar.id(),
                                       H5P_DEFAULT, H5P_DEFAULT), H5Aclose);
    const std::uint64_t digest = checksum(field);
    if (H5Dwrite(dataset.id(), H5T_NATIVE_DOUBLE, H5S_ALL, H5S_ALL, H5P_DEFAULT, field.data()) < 0
        || H5Awrite(attribute.id(), H5T_NATIVE_UINT64, &digest) < 0
        || H5Fflush(file.id(), H5F_SCOPE_GLOBAL) < 0) {
        throw std::runtime_error("cannot write HDF5 checkpoint");
    }
    return digest;
}
