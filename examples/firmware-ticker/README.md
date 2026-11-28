# Cortex-M3 firmware ticker

This freestanding C++ example runs on QEMU's MPS2 AN385. It writes to UART
through memory-mapped registers and uses the Cortex-M SysTick interrupt to
print a recurring `tick`. A global C++ constructor calls the shared ticker
library before `main()`. The firmware checks the constructor result,
initialized data, and zero-initialized data before enabling interrupts.

With the Arm bare-metal GCC C/C++ toolchain and QEMU installed, run:

```sh
easypp build --board mps2-an385
easypp run --board mps2-an385
```

The console starts with `startup checks passed`, then prints `tick` until you
stop QEMU with Ctrl+C. The board can also be inferred from the single
`src/firmware/mps2-an385/` folder. `easypp test` tests the ticker library on
the host. The firmware output is `build/firmware/mps2-an385/debug/firmware.elf`.
