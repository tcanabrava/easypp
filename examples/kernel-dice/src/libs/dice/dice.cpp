#include "dice.hpp"

#include <fstream>
#include <stdexcept>

namespace dice {
int read_d20(std::istream& source)
{
    const int roll = source.get();
    if (roll < 1 || roll > 20) {
        throw std::runtime_error("expected one d20 result in the range 1–20");
    }
    return roll;
}

int roll_d20()
{
    std::ifstream device("/dev/easypp-d20", std::ios::binary);
    if (!device) {
        throw std::runtime_error("cannot open /dev/easypp-d20; check that easypp_d20 is loaded");
    }
    return read_d20(device);
}
}
