#include "registers.hpp"
#include "ticker/ticker.hpp"

namespace {
volatile unsigned seed = 41;
volatile unsigned ticks;

struct StartupCheck {
    unsigned value;

    StartupCheck()
        : value(next_tick(seed))
    {
    }
};

StartupCheck startup_check;

void print(const char* message)
{
    while (*message) {
        while (register_at(uart0::state) & uart0::tx_full) {
        }
        register_at(uart0::data) = static_cast<unsigned char>(*message++);
    }
}
}

extern "C" void SysTick_Handler()
{
    ticks = next_tick(ticks);
}

int main()
{
    register_at(uart0::baud_divider) = 217;
    register_at(uart0::control) = uart0::tx_enable;
    if (seed != 41 || ticks != 0 || startup_check.value != 42) {
        print("startup checks failed\r\n");
        for (;;) {
            asm volatile("wfi");
        }
    }
    print("startup checks passed\r\n");

    register_at(systick::reload) = 4'000'000 - 1;
    register_at(systick::current) = 0;
    register_at(systick::control) = systick::enable | systick::interrupt | systick::cpu_clock;

    unsigned printed = 0;
    for (;;) {
        asm volatile("wfi");
        const unsigned count = ticks;
        if (count != printed) {
            printed = count;
            print("tick\r\n");
        }
    }
}
