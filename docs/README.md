# easypp documentation

[Repository home](../README.md)

- [Getting started](getting-started.md) walks through a small assignment, the project layout, and everyday commands.
- [Comparison with other tools](comparison.md) sets easypp beside Make, CMake, Meson and xmake, and beside Spack and EasyBuild on a cluster, and shows five existing HPC codes built with easypp.
- [Grading an assignment](getting-started.md#grading-an-assignment) shows how to verify the test environment and export feedback.
- [Classroom pilot](classroom-pilot.md) gives students and instructors a short walkthrough to try with a release archive.
- [Building C and C++ projects](build.md) covers dependency discovery, C++ modules, tests, sanitizers, Conan, and project installation.
- [Writing a build plugin](build-plugins.md) describes how to build a source dependency with an external tool.
- [Headers that do not name their library](header-providers.md) lists the workarounds in dependency discovery and what those libraries could change.
- [C and C++ API documentation](build.md#c-and-c-api-documentation) shows how to extract comments with Doxygen, MrDocs, QDoc or Sphinx and Breathe.
- [Qt, KDE Frameworks, and GLib](desktop.md) covers code generation, QML, and runtime resources.
- [Batch experiments](experiments.md) covers local and Slurm arrays, frozen inputs and experiment provenance.
- [CUDA, HIP and HPC](hpc.md) covers CUDA and HIP builds, Lmod, EasyBuild, MPI, Slurm, and recipes that install your project on a cluster.
- [Firmware, kernel modules, and QEMU](platforms.md) covers bare-metal and cross-target builds.
- [Releasing easypp](releasing.md) covers the 0.1 support scope, binary installation, and release workflow.
- [CLI migration guide](compatibility.md#upgrading-pre-10-scripts) maps earlier invocations to the current commands.
- [1.0 compatibility contract](compatibility.md) describes the project layout, command behavior, and versioned reports.
- [1.0 analysis and release plan](1.0-plan.md) prioritizes fixes and lists the evidence needed to qualify a candidate.
- [Building and contributing to easypp](development.md) covers installation from source and testing the workspace.
- [Architecture and line-count review](architecture-review.md#phase-two-structural-simplification) tracks the active item, review order and measurements.
- [Review follow-up](review-follow-up.md) proposes priorities for releases, library interfaces, native packages and Boost metadata.

See the [examples directory](https://github.com/tcanabrava/easypp-examples) for runnable projects and the
[code map](../CODEMAP.md) for the Rust workspace structure.
