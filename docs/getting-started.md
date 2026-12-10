# Getting started

[Documentation index](README.md)

## Your first assignment

After [installing easypp](development.md#building-easypp) and a C++ compiler, create
`src/bin/main.cpp` in an empty directory. This is the entire project at first.

```cpp
#include <iostream>

int main() { std::cout << 42 << '\n'; }
```

Run `easypp run`. It compiles the program and prints `42`.

Create `src/libs/score/score.hpp` containing `int score(int points);`.
Replace the body of `main` with
`std::cout << score(21) << '\n';` and add `#include "score.hpp"`.
Run `easypp run` again. The compiler reports a missing header, and
easypp points you to `#include "score/score.hpp"`. Change the include
and rerun. Now compilation succeeds, and the linker reports that
`score(int)` has no definition.

Add `src/libs/score/score.cpp` to supply that definition.

```cpp
#include "score.hpp"

int score(int points) { return points * 2; }
```

`easypp run` prints `42` again. To check the library independently, create
`src/tests/score_test.cpp`.

```cpp
#include "score/score.hpp"

int main() { return score(21) == 42 ? 0 : 1; }
```

Run `easypp test`. A test passes when its program returns zero. If the
toolchain itself fails, use `easypp doctor`. To inspect a failed build
command, rerun it with `--verbose`.

## Project layout and commands

```text
project_root/
    src/
        thirdparty/          third-party headers, added with -isystem
        libs/
            static_lib1/     -> build/<profile>/lib/libstatic_lib1.a
            static_lib2/
        bin/
            first_exec.cpp   -> build/<profile>/bin/first_exec
            second_exec/     a folder = one multi-file executable
        tests/
            first_test.cpp   -> passes when it exits with 0
```

```sh
easypp new hello && cd hello
easypp run                # build and run (pick one with `easypp run <name>`)
easypp test               # build and run src/tests: in parallel, 60 s limit each
easypp debug [name]       # build and start a program or test under lldb
easypp fmt [--check]      # format with clang-format (--check: report only)
easypp lint                # check for common bugs with clang-tidy
easypp export-cmake       # write a CMakeLists.txt that builds the same way
easypp build --release    # -O2 -DNDEBUG instead of -O0 -g
easypp info               # what was discovered, and what links to what
easypp doctor             # check the toolchain and project dependencies
easypp clean
```

Run `easypp --help` to list commands. Use `easypp help run` for a command's
options or `easypp help deps add` for a nested command.

`easypp doctor` works before you create a project. Inside a project it also
checks the tools and libraries it can infer from the sources, including Qt,
OpenMP, CUDA, and Conan setup. It reports required fixes without creating
project build files or installing packages. Use `--release` to check the
Release profile.
