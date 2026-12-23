# Easypp 1.0 review tracker

**Next check** — Push this branch and verify hosted CI for the Git transport and
gSOAP fixes and the new native tests. GitHub listed no CI run for this review
branch on 23 December. No 1.0 candidate has been qualified.

| Last reviewed on 23 December 2026 | Revision |
| --- | --- |
| Last reviewed code and CI | `review/1.0-native-qualification` at `0bbc31f`, plus the sanitizer runtime hint that follows it |
| Last verified hosted baseline | [`277e2c5` · all seven jobs passed](https://github.com/tcanabrava/easypp/actions/runs/51266181293) |
| Development version and [example pin](catalog.rev) | `0.1.0` · [`182132a`](https://github.com/tcanabrava/easypp-examples/tree/182132aec68c44ee619b841c0edb7ac09ffe93e5) |

Use this file for current status. Keep detailed reproductions and historical
measurements in the [original plan](docs/1.0-plan.md). See the [code map](CODEMAP.md)
for source and test locations and the [compatibility contract](docs/compatibility.md)
for stable behavior.

## How to resume

1. Check `git status -sb`, `git log -5 --oneline` and `catalog.rev`. Confirm
   the branch and exact CI revision before carrying forward a result.
2. Keep the CLI contract frozen. Work on a review branch, preserve local edits,
   and follow [AGENTS.md](AGENTS.md). For a defect, reproduce it, add a failing
   regression, fix the responsible layer and rerun the affected workflows.
3. Update the relevant box with the commit, platform and evidence. Record
   failures and the reason for any skip. Reopen checks affected by later changes.
   The boxes below distinguish development checks from release qualification.

## Open review work

- [ ] **HIGH · Native toolchains.** Check [CI](.github/workflows/ci.yml) for
  `5b4944d` or a descendant containing both review commits. Record Apple Clang
  on macOS ARM64 and MSYS2 UCRT64 GCC on Windows x64. Check the compiler log,
  [native tests](tests/native_host.rs) and folder rollback tests. Verify missing
  compilers, invalid C flags, absent output, selective header rebuilds and a
  subsequent no-op build. A Windows Rust target check cannot qualify MSVC for C++.
- [ ] **HIGH · Git transport.** The move from the Git CLI to `gix` in `94c724a`
  and `c1ad78e` ignored `http.sslCAInfo` and `http.proxy`, stopped after 30 seconds
  without a response, hid the cause of a failure and let `easypp deps install`
  wait for a login on the terminal. The [shared transport](crates/provision/src/git.rs)
  restores these behaviors on Linux, with an [HTTPS regression](tests/cli/dependency_managers.rs).
  The timeout was checked by hand with a 33-second response. Check the fix in
  hosted CI. The two transport crates type-check for Windows, but certificate handling
  there has not been run. `http.sslVerify=false` is still ignored, so those
  connections fail instead of skipping verification.
  `64bffcb` still ignored `http.<url>.*` settings, bypassing a proxy set for one
  host, and rejected SOCKS proxies. Both now match Git 2.56.1 in 21 local cases
  covering certificates, proxies, tokens and precedence.
- [ ] **HIGH · Missing prerequisites.** Repeat the [negative CI checks](docs/1.0-plan.md#1-restore-confidence-in-ci)
  on hosted runners. A missing required tool must fail the relevant job. Record
  exactly which optional examples skipped and why. An audit of early returns in
  the CLI tests found three that can pass without running in the main Linux job.
  The two [SOAP tests](tests/cli/soap.rs) lacked their tools, which CI now
  installs and checks. The [kernel generator test](tests/cli/platforms.rs) needs
  headers for the host kernel, which CI does not provide or check. It passed
  locally on Linux 7.3.9 with headers installed.
- [ ] **HIGH · gSOAP C clients.** They failed to compile, because gSOAP needs GNU
  declarations and empty structs that the strict C flags reject. Its test hid this
  by probing `wsdl2h --version`, which gSOAP rejects. Native builds also never
  applied the intended `-w` to generated SOAP, Protocol Buffers and GDBus sources.
  With both fixed, the SOAP tests pass natively and through CMake in an Arch
  container with gSOAP 2.8.149, using Clang and GCC. Check them in hosted CI.

## Development checks completed

- [x] **CI reliability.** The [catalog harness](tests/cli/examples.rs) checks
  optional prerequisites before execution. Compiler and test errors containing
  dependency-like messages fail the suite. Linux missing-tool checks ran locally.
- [x] **Incremental builds.** Compared clean, edited and repeated builds with
  GCC and Clang. Covered compiler wrappers, response files, header shadowing,
  SDK directory replacement, indirect and dangling links, and library searches
  in driver arguments. See [regressions](tests/cli/incremental.rs) and `b559aaa`.
- [x] **Visibility and shared flags.** Tested static and shared installations
  through native and CMake builds with independent CMake and pkg-config clients.
  Keep discovery generic. The [consumer matrix](paper/eval/visibility/README.md)
  and [Vinnie Falco follow-up](docs/review-follow-up.md#where-inference-stops)
  document ABI conflicts, private flags and limits of automatic inference.
- [x] **Installation and recovery.** Checked interrupted updates, concurrent
  writers, local edits, relocation and uninstall. The [hosted baseline](docs/1.0-plan.md#3-check-the-boundaries-of-support)
  also covered signed dylibs and recovery after a failed DLL update.
- [x] **Automation and first use.** Checked [frozen reports](tests/cli/reports.rs),
  grading outcomes, help, prefixes and completions. Generated all five completion
  scripts. Interactive checks covered Bash and Zsh.
- [x] **Native diagnostics.** `d52d77a` fixed false readiness when C flags were
  invalid or the compiler produced no output. `5b4944d` added compiler reporting
  to CI. On Linux, 523 release tests passed across the workspace, documentation
  and ReFrame runs. Formatting, Clippy, the beginner walkthrough and installed
  student, staging, grading, fresh-cache Conan and documentation checks passed.
  Linux also type-checked the Windows Rust target with LLVM tools and MinGW
  headers. This check did not run Windows binaries.
- [x] **Changes merged from `main`.** Reviewed `f430458` through `277e2c5` after
  the rebase. Compared `gix` with the Git CLI for tags, pins, file modes,
  line endings, encodings, filters, submodule folders and protocol limits.
  Only the transport differences above needed a fix. With it, 524 release tests,
  formatting, Clippy, the beginner walkthrough, native tests on stable Rust,
  installed student and Conan checks and both visibility backends passed on Linux.
  The x86-64 and ARM64 musl binaries built in the `cross` 0.2.5 images. The
  [release workflow](.github/workflows/release.yml) has not run since the change.

## Qualify the Linux x86-64 candidate

The [latest rehearsal](docs/1.0-plan.md#linux-development-rehearsal-on-december-23-2026)
passed on Arch Linux and Ubuntu 24.04 with a development archive from `0bbc31f`.
Use the [current release procedure](docs/releasing.md) and record the exact
artifact in the [candidate record](docs/1.0-plan.md#candidate-record).

- [ ] **Version and inputs.** Align workspace and internal dependency versions,
  lockfile, release examples, docs and [EasyBuild recipe](packaging/easybuild/).
  Verify the catalog commit is available, and compare locked Cargo metadata with
  `easypp --version`.
- [ ] **Build and CI.** Record the candidate commit, CI jobs, x86-64 musl
  binary and archive SHA-256 values. Rerun the visibility matrix on both backends.
- [ ] **Archive and upgrade.** Use the same archive on Arch Linux and Ubuntu
  24.04 with Clang. Run [student, staging and grading](.github/scripts/installed-smoke.sh)
  on both, plus fresh-cache Conan and documentation on Arch. Run the
  [upgrade check](.github/scripts/upgrade-smoke.sh) against an identified baseline
  on both. Label a development baseline explicitly.
- [ ] **Classroom pilot.** Follow the [30-minute handout](docs/classroom-pilot.md)
  with a student and instructor using the archive. Record time to first passing
  test, interventions, confusing diagnostics, the result `42` and all four
  grading outcomes from a separate checkout.
- [ ] **Release decision.** Hold for a reproducible wrong build, data loss,
  a broken stable workflow, a hidden required failure or an unverified archive.
  After maintainer approval, the [tag workflow](.github/workflows/release.yml)
  builds and publishes the assets. Verify public downloads and checksums, and
  repeat artifact checks if the bytes differ.

## Outside the 1.0 release scope

- Keep macOS and Windows experimental. Repeat discovery, build and Slurm launch
  on Iris and Aion before claiming stable HPC support.
- Revisit unrelated global flags after the CLI freeze. Defer `easypp package`,
  installers and new platform support.
