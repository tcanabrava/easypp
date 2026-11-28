#pragma once

#include <stdint.h>

inline volatile uint32_t& register_at(uintptr_t address)
{
    return *reinterpret_cast<volatile uint32_t*>(address);
}

namespace uart0 {
inline constexpr uintptr_t data = 0x40004000;
inline constexpr uintptr_t state = 0x40004004;
inline constexpr uintptr_t control = 0x40004008;
inline constexpr uintptr_t baud_divider = 0x40004010;
inline constexpr uint32_t tx_full = 1;
inline constexpr uint32_t tx_enable = 1;
}

namespace systick {
inline constexpr uintptr_t control = 0xe000e010;
inline constexpr uintptr_t reload = 0xe000e014;
inline constexpr uintptr_t current = 0xe000e018;
inline constexpr uint32_t enable = 1;
inline constexpr uint32_t interrupt = 2;
inline constexpr uint32_t cpu_clock = 4;
}
