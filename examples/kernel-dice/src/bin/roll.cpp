#include "dice/dice.hpp"

#include <exception>
#include <iostream>

int main()
{
    try {
        for (int round = 1; round <= 3; ++round) {
            const int roll = dice::roll_d20();
            std::cout << "d20 roll " << round << ": " << roll << '\n';
        }
    } catch (const std::exception& error) {
        std::cerr << error.what() << '\n';
        return 1;
    }
}
