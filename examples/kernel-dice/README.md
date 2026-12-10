# Kernel dice roller

An example of one project with a Linux kernel module, a C++ library, and a
command-line client. The module registers a read-only character device,
`/dev/easypp-d20`. Every nonempty read returns one byte containing a fresh
roll from 1 to 20. The C++ library talks to the device and validates the
response. The client asks for three rolls and prints them.

```text
src/kernel-module/easypp_d20.c   kernel module and character device
src/libs/dice/                  C++ device interface
src/bin/roll.cpp                command-line client
src/tests/dice_test.cpp         protocol tests with an in-memory stream
```

## Try it in QEMU

From this directory, point easypp to a
[configured ARM64 kernel build](../../docs/platforms.md#linux-kernel-modules) with
an `arch/arm64/boot/Image` and `CONFIG_DEVTMPFS=y`. The guest uses devtmpfs
to expose the device after the module registers it.

```sh
easypp kernel-test --target aarch64-linux-gnu --kernel-build /path/to/kernel-build --program roll
```

easypp builds the module and client, loads the module inside the guest,
runs the client, and unloads the module. The console shows three d20 rolls.
The same invocation checks that the rolls are in range by requiring the client
to exit successfully.

On a Linux host with matching kernel headers, `easypp build` produces both
the native kernel module and the native client. `easypp test` runs the C++
library tests without requiring a loaded module.
