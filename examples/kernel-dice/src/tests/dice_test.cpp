#include "dice/dice.hpp"

#include <sstream>
#include <stdexcept>
#include <string>

int main()
{
    std::istringstream sample(std::string {"\x01\x14"});
    if (dice::read_d20(sample) != 1 || dice::read_d20(sample) != 20) {
        return 1;
    }

    for (const auto* invalid : {"", "\x15"}) {
        std::istringstream source(invalid);
        try {
            dice::read_d20(source);
            return 1;
        } catch (const std::runtime_error&) {
        }
    }
}
