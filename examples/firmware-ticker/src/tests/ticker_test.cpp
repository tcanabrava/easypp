#include "ticker/ticker.hpp"

int main()
{
    return next_tick(0) == 1 && next_tick(41) == 42 ? 0 : 1;
}
