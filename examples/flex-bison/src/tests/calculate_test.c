#include "calc/calc.h"

int main(void)
{
    return evaluate("20 + 22") != 42 || evaluate("1 + 2 + 3") != 6;
}
