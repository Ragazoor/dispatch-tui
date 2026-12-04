# Why the full verify run is slow (research, 2026-12-02)

Task: tarik (#99709). Research only; no code changed. A follow-up epic holds the fixes.

## Summary

A full `./scripts/verify.sh` run takes 18 to 25 minutes in a task worktree.
About three quarters of that is compiling, and the same code is compiled
several times. The largest single step is the in-memory reducer test crate
(`spacetime/module-tests`), which most branches do not touch. The machine is
also overloaded while agents work, which stretches every step.

The floor with nothing to compile is about 5 minutes: 1 minute of shell
checks, 1 minute of module test runs and 3 minutes of `cargo test` run time.

## Two measured runs

Both ran on the operator's machine (22 cores, `CARGO_BUILD_JOBS=8`,
`RUSTC_WRAPPER=sccache`), with other agents building at the same time.

| Step | tarik (#99709), cold worktree | nikolaj (#99706), main crate warm |
|---|---|---|
| Load average at start / end | 36 / 174 | busy; at least two other verify runs |
| toolchain, fmt | 3s | - |
| clippy, no features | 1m 26s | 2m 12s |
| clippy, all targets | 3m 27s | 3m 14s |
| shell checks (doc-symbols 14s, doc-headings 9s, rustdoc-links 30s, rest 11s) | 1m 04s | not timed |
| module: wasm check | 27s | 13s |
| module: unit tests | 27s | 35s |
| module-tests: build | 3m 41s | 12m 48s |
| module-tests: run (34 binaries) | 51s | not timed |
| `cargo test` build | 4m 01s | 1m 00s |
| `cargo test` run | 2m 47s | about 2m 10s |
| **Total** | **18m 15s** | **about 25m** |

tarik's run is in the scratchpad log only; nikolaj's figures come from cargo's
`Finished` lines in their log, reported by nikolaj.

Inside the `cargo test` run (34 binaries, run one after another):

| Binary | Time | Tests |
|---|---|---|
| `tests/spacetime_module.rs` | 79s | 27 |
| `tests/memory_caller_conformance.rs` | 53s | 42 |
| lib unit tests | 25s | 7392 |
| the other 31 | about 10s | - |

Inside the `cargo test` build (`cargo --timings`, 350 units, 117 fresh):

| Unit | Time |
|---|---|
| `dispatch_tui` lib, test build | 118s |
| `dispatch_tui` lib | 50s |
| `onig_sys` build script | 34s |
| `memory_caller_conformance` test | 14s |
| each other integration test | 2 to 4s |

## Findings

### 1. `spacetime/module-tests` is the largest step and almost always cold

- It costs 4.5 minutes here and 13 minutes or more in nikolaj's run.
- Only verify builds it. Of about 365 worktrees, 4 have its `target` directory.
  So every task pays the cold build once, at wrap-up.
- It has 34 test files. Cargo links each as its own binary, and each links V8:
  34 binaries of about 630 MB. Its `target` is 25 GB per worktree
  (`docs/testing.md` says 6 GB).
- Its inputs are `spacetime/module/src`, its own `tests/`, the two lock files
  and the toolchain pin. A branch that changes none of them gets the same
  result as `main`.
- Why nikolaj's build was 3.5 times slower than tarik's is not proven. tarik's
  run started 30 minutes later and likely read nikolaj's objects from sccache.
  Load is the other candidate.

### 2. The main crate is compiled four times

- clippy without features, clippy for all targets, the lib build and the lib
  test build each run the whole crate through the compiler.
- The crate is one unit of 309,000 lines; 166,000 of them are tests inside
  `src/`. The lib test build alone takes 118s, and no parallel job count
  helps a single crate much.
- sccache cannot help here. Its stats list 2,832 calls refused as
  `incremental` and 5,196 as `crate-type`: the repo's own crates and every
  test binary are never cached. Only third-party crates are.
- The sccache store is full (50 GiB of 50 GiB), so it evicts. The hit rate is
  69% overall and 75% for Rust.

### 3. The two live-store test binaries take 2 of the 3 test minutes

- Each test starts its own SpacetimeDB instance and publishes the module to it
  (`published_instance` in `tests/spacetime_module.rs`, the scenario setup in
  `tests/memory_caller_conformance/scenario.rs`): 69 instance starts and
  publishes per run.
- Cargo runs test binaries one after another, so the two do not overlap.

### 4. The machine is overloaded

- Load average was 36 at the start and 174 at the end, on 22 cores. System CPU
  pressure was about 40% (`/proc/pressure/cpu`, "some").
- Swap is full (7 of 7 GB). The agents slice holds 41 GB of its 53 GB soft
  limit. No OOM kill happened.
- This run's own cgroup was stalled on CPU for 135s of 1095s. It used 2,389
  CPU-seconds, so most of the wall time was real work, not waiting.
- Each agent may use 8 build jobs. Several verify runs at once exceed 22 cores.

### 5. Smaller items

- The shell checks take 64s and run one after another. `check-rustdoc-links.sh`
  runs `cargo doc` (30s), a fifth compile of the crate.
- `verify-level.sh` has three levels. Anything outside `docs/` is "full",
  including a change to one shell script or one skill file.
- Disk: a worktree that ran verify holds about 37 GB of build output
  (10 to 20 GB root, 1.6 GB module, 25 GB module-tests). `.worktrees` is 220 GB.
- `docs/testing.md` timings are stale: it says 6 minutes cold, 60s warm, a 5s
  lib target with 5,926 tests and 6 GB for module-tests.

## Fix candidates, by expected gain

Every candidate must keep one rule: a rebase wrap-up lands on `main` with no
push and no CI, so verify is the only gate those commits meet (`gates.sh`
header). Skipping a step is safe only when the branch cannot change its result.

| # | Fix | Saves per cold run | Must stay covered |
|---|---|---|---|
| 1 | Run `check-spacetime-module.sh` only when `spacetime/`, its lock files or `rust-toolchain.toml` changed against the base | 5 to 14 min, and 25 GB | Same diff rule as `verify-level.sh`; CI still runs it on every push |
| 2 | Merge the 34 module-tests files into one test binary | most of the link time and about 22 GB when the step does run | Same tests, one harness |
| 3 | Start one store per live-test binary, or run the two binaries side by side | up to 1.5 min | Tests must not share rows; needs a design |
| 4 | Stop compiling the crate four times: fold the no-features clippy into a cheaper check, or share work between clippy and the test build | 1 to 3 min | The dead-code catch of the no-features run |
| 5 | Split the big crate, or move in-crate tests, so unchanged parts are cached | minutes on every run, cold and warm | Large refactor; needs its own design |
| 6 | Limit how many verify runs execute at once (a lock or queue), and raise the sccache cap | spreads load; removes the worst cases | - |
| 7 | Run the shell checks in parallel with the cargo steps | about 1 min | Output must stay readable |
| 8 | More verify levels (scripts only, skills only) | whole run for those branches | Each level needs a proof that tests do not read the path |
| 9 | Refresh the timings in `docs/testing.md` | none | - |

Fix 1 alone turns nikolaj's 25 minutes into about 11. Fixes 1, 3, 4 and 7
together put a cold run near 9 minutes on a busy machine.

## Open questions

- Why the same module-tests build took 3m 41s in one worktree and 12m 48s in
  another 30 minutes earlier. Partly answered by abiola (#99718) on
  2026-12-04, not proven:
  - 3m 41s is the normal figure. Five other builds from an empty `target`
    on 2026-12-04, with the 34 binaries, took 3m 11s to 3m 56s.
  - Linking dominated those builds. A run in a worktree whose third-party
    crates were already built compiled three crates and still took 2m 16s:
    the 34 V8 links (about 630 MB each, about 1.1 GB of memory each).
  - So the 12m 48s run most likely paid two costs at once. Its links ran
    while swap was full (7 of 7 GB), so up to 8 parallel links paged. Its
    third-party objects were likely not in sccache yet, or evicted, since
    the store is full at 50 GiB; tarik's run 30 minutes later read them.
  - sccache 0.17 keys on the worktree path, so the module crate itself
    (a path dependency) never hits across worktrees; only registry crates
    do (adel, #99720, `docs/plans/2026-12-04-crate-split-design.md`).
  - What would settle the cache share: one build from an empty `target`
    with `RUSTC_WRAPPER` unset, with the load recorded. Near 12 minutes
    means a cold cache is enough; near 4 points to load. Not run: the
    merge into one test binary (`5fa09910`) removed the 34 links, so the
    question no longer decides a fix. The run limit (#99718) addresses
    the load side.
- Whether a faster linker (`lld` is installed, `mold` is not) cuts the 34
  test-binary links; not measured.
- Whether the live-store tests can share one instance without sharing state.
