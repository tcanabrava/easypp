# easypp-platforms

Builds and runs code that does not run as an ordinary program: bare-metal
firmware and Linux kernel modules.

It focuses on

- **Firmware.** `firmware` compiles `src/firmware` for a board, links it with
  the board's startup code and linker script, and runs the image in QEMU or
  with the board's own command. Boards come from the built-in
  [catalog](src/firmware/boards.toml) or a project's `board.toml`.
- **Kernel modules, on Linux.** `kernel` generates the Kbuild inputs for
  `src/kernel-module`, lets Kbuild compile them, and can load the modules in a
  small QEMU guest to test them.

Ordinary programs for another architecture or for Windows are not handled
here. They go through the usual [build engine](../build/README.md) with a
target from [easypp-core](../core/README.md).

```sh
cargo test -p easypp-platforms
cargo test --test cli platforms::
```

[Code map](../../CODEMAP.md) ·
[Firmware, kernel modules and QEMU](../../docs/platforms.md)
