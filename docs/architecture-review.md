# Architecture and line-count review plan

Baseline on 26 December 2026 at `189fe39` on `review/1.0-interrupts`.
See the [release review tracker](../REVIEW-PLAN.md), [code map](../CODEMAP.md)
and [compatibility contract](compatibility.md). Keep the 1.0 freeze in place.
Fix demonstrated defects first. Schedule broader restructuring separately.

## Scope

Keep HPC support and package generation in easypp. Preserve module discovery,
Slurm, batch experiments, CMake export, EasyBuild and Spack recipes, and all
existing archive formats. Reduce duplication across these workflows while
retaining their tests and platform coverage. Measure savings across the
whole workspace so moving code between crates cannot count as a reduction.

## Baseline

Count Rust files in `src/` and `crates/` across all platforms. Run the
[optional counter](../.github/scripts/loc.rs) from the repository root.
Pass a checkout or extracted tree as the last argument to compare revisions.

```sh
cargo +nightly -Zscript .github/scripts/loc.rs
```

Nightly Cargo is only needed to run the standalone script. It uses Rust
token spans to count nonblank code lines and reports embedded tests
separately. It recognizes `tests.rs`, top-level modules named `tests`,
`#[test]` functions and `#[cfg(test)]` helpers. It does not inspect the
top-level `tests/` directory or expand macros. New test conventions may
require updating these rules.

The original cloc estimate of 39,598 production Rust lines at `189fe39`
undercounted code. For example, cloc 2.10 interpreted a comment opener
inside a string in [source.rs](../crates/core/src/source.rs) as a comment.
The table uses the Rust counter for both revisions. Another 976 code lines
in other languages, manifests and templates were counted separately with
`cloc --timeout=30 --force-lang=C++,in src crates` at the baseline.

| Production Rust | `b559aaa` | `189fe39` | Change over 100 commits |
| --- | ---: | ---: | ---: |
| build | 8,587 | 9,518 | +931 |
| deps | 5,262 | 6,732 | +1,470 |
| packaging | 4,143 | 5,422 | +1,279 |
| CLI | 3,784 | 4,024 | +240 |
| core | 3,492 | 4,249 | +757 |
| experiments | 2,843 | 2,839 | −4 |
| hpc | 2,538 | 2,538 | 0 |
| provision | 1,797 | 1,956 | +159 |
| platforms | 1,388 | 1,387 | −1 |
| runner | 1,186 | 1,198 | +12 |
| **Total** | **35,020** | **39,863** | **+4,843** |

Production Rust grew 13.8% in this window. Dependency resolution, packaging
and builds account for 3,680 of the added lines. Keep the existing crate
boundaries and aim to make each decision once across consumers.

## Work in priority order

- [x] **HIGH · Named debug targets.** At the baseline, a program whose only
  source is generated runs with `run demo`, while `debug demo` reports
  `no program named 'demo'. Available: demo` or debugs a same-named test.
  Use the declared outputs for selection. Verify program precedence, fallback
  to tests, exclusions, one planning pass and isolation of unrelated jobs.
  See [selection tests](../tests/cli/build_selection.rs).
- [x] **HIGH · Project inventory.** Share executable enumeration and
  file selection across [discovery](../crates/build/src/project.rs), test
  listing and [HPC prerequisites](../crates/deps/src/requirements.rs).
  Preserve the broader search for shared headers during unfiltered HPC
  scans. Apply vendor exclusions before collecting header search paths.
  Use the discovered exclusions for CLI suggestions, package headers
  and recipe inputs.
- [ ] **HIGH · Command preparation.** The 600-line
  [run_action](../src/main.rs) repeatedly classifies commands. Resolve target
  selection, provisioning permissions and generation mode once. Preserve
  lock lifetimes, Slurm re-entry, frozen reports and compiler-free commands.
  Review [watch](../src/watch.rs) and [doctor](../src/doctor.rs) before sharing
  preparation. Keep watch state fresh across edits.
- [ ] **HIGH · Header resolution.** [System](../crates/deps/src/system.rs)
  and its submodules account for 3,050 production lines. Share provider
  selection evidence between builds, explanations and HPC probes. Preserve
  precedence, pinned packages, cache invalidation and separate usability
  checks. Collect diagnostic candidates only on request. Test ambiguous
  pkg-config and CMake providers and MPI installations.
- [ ] **MEDIUM · Native and CMake builds.** Follow the existing shared
  [binding plan](../crates/deps/src/codegen/inputs.rs) for resource ownership
  and source classification where the backends agree. Compare static and
  shared Qt resource behavior in [export](../crates/packaging/src/export.rs)
  and native builds. Keep CMake-specific commands in the exporter.
- [ ] **MEDIUM · Diagnostics.** Reuse known project inputs and compiler
  evidence in [hints](../crates/build/src/hints.rs). Check misleading hints
  as well as successful suggestions before expanding C++ heuristics.
- [x] **LOW · Common utilities.** Replaced [bundle hashing](../crates/packaging/src/bundle.rs)
  with [digest_file](../crates/core/src/generated.rs). The file is still opened with
  `File::open`. The archive test now finds Info-ZIP via PATH.
- [x] **INFO · Measurement and scope.** The standalone counter reproduces
  the filtered baseline. Compare each change with its own baseline and
  record affected checks. Treat 37k production Rust lines as an exploratory
  goal. Do not gate CI on it or remove tests, diagnostics, recovery or
  platform support to reach it.

## Local verification on Linux

Working tree based on `189fe39`, 26 December 2026. The new regression first
ran the wrong generator. The fix shares target discovery with test listing
and reuses the plan if an HPC scan requests it early. The test checks a
single planning pass, program precedence and fallback after exclusion.
A separate manual check launched a generated-only program from a subdirectory
with a stub debugger, both with and without the HPC scan.

The next three regressions failed before the inventory changes. A Markdown
example loaded an unnecessary Lmod module and wrote a lock file, an excluded
vendor hid a missing dependency, and `run missing` suggested an excluded
program. They now pass.

The working tree passed 196 workspace library tests, 55 targeted CLI
tests and seven native host tests on stable Rust. This includes all 11 HPC
and six package tests. Selection, generator, beginner and native host tests
ran outside the sandbox because LeakSanitizer needs process tracing.
Workspace formatting and release Clippy passed. Full release and installed
smoke suites remain outstanding.

The Rust counter measured **39,861 production lines** in the working tree,
two fewer than the baseline. CLI and packaging removed 39 lines combined.
Build, core and HPC added 37. The counter also passed a small fixture with
a comment opener in a string, a block comment, and standalone and inline tests.
