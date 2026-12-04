# Split the main crate so unchanged code is cached (design, 2026-12-04)

Task: adel (#99720), epic #69734. Research and design only; no code changed.
Background: `docs/plans/2026-12-02-verify-speed-research.md` (tarik, #99709).

> **Correction (atsuko, #99782, 2026-12-04).** Item 1's cross-worktree claim
> does not hold for the real bindings crate: with `SCCACHE_BASEDIRS` set, a
> second worktree path still missed the cache (13s), while the same path hit
> (0.6s). The measurement and its cause are in
> `GeneratedBindingsAreACrateOfTheirOwn` (docs/specs/dispatch.allium). The
> split landed without `SCCACHE_BASEDIRS`. Item 1's "no edge to cut" missed
> one: `src/sync/memory_caller/convert.rs` had `From` impls between module
> and bindings types, which the orphan rule forbids once both are foreign
> crates; a local `Mirror` trait replaced them. Any further split meets the
> same rule wherever a `From` impl joins two types that end up in other crates.

## Recommendation

1. **Extract only the generated `src/spacetime/bindings` into its own crate.**
   It has no `crate::` paths, so no dependency edge has to be cut. It changed
   in 19 of 202 code-changing landings. Standalone it compiles in 17.6s (load
   ~45), next to 49s for the whole `dispatch_tui` lib. Today that work is
   repeated in every pass over the crate (lib, lib test, both clippy runs,
   rustdoc). As its own crate it is built once per worktree, and with
   `[profile.dev.package.<name>] incremental = false` (cargo accepts it) and
   a per-worktree `SCCACHE_BASEDIRS`, sccache serves it across worktrees:
   a rebuild took 2.5s and 1.4s from another path in the spike.
2. **Do not do the full workspace split now.** It is a large refactor, and on
   the last 202 code-changing landings on `main` it would have skipped only
   about 28% of the in-crate test lines.
3. **Run a spike on `serde_json::json!` in the `mcp` tests.** It is the
   largest macro expansion in the lib test build; its cost in seconds is not
   measured.
4. **Close the faster-linker idea.** rustc already links with LLD, and links
   of the main crate's binaries are a small share.

Revisit the full split if branches start to concentrate in one part of the
tree, or if the core layer (`models` and friends) changes less often.

## What was measured

All on the operator's machine, under load (load average 40 to 115 on 22
cores), so absolute times are inflated; proportions are what matter.

### Where the lib test build goes

`cargo test --no-run --timings` in a cold worktree: 197s total; the
`dispatch_tui` lib test unit 106s, the lib 49s, every integration test
2 to 13s.

`-Ztime-passes` on the lib test unit (non-incremental, load ~110):

| Pass | Time | Share |
|---|---|---|
| total | 189s | 100% |
| MIR borrow checking (incl. MIR building) | 68s | 36% |
| macro expansion | 53s | 28% |
| type checking | 30s | 16% |
| codegen (to LLVM IR and LLVM passes) | 28s | 15% |
| link | 0.8s | 0.4% |

So about 80% is front end, which rustc runs on one thread per crate. The
seconds are inflated by load; a later rebuild of the same unit took under
80s. Read the shares, not the seconds.

`-Zmacro-stats`, top lines expanded in the lib test build:

| Macro | Uses | Lines expanded |
|---|---|---|
| `serde_json::json_internal!` | 17,144 | 206,210 |
| `#[test]` | 4,933 | 176,510 |
| `#[tokio::test]` (and its inner `#[test]`) | 2,550 | 222,292 |
| `assert_eq!` | 7,487 | 85,607 |
| serde derives | ~300 | ~61,000 |
| `#[async_trait]` | 109 | 38,881 |

`json!` is called 1,203 times, 1,107 of them under `src/mcp/`. Its recursive
expansion is about a quarter of all expanded bytes. Each expansion is then type
checked and borrow checked too. How many seconds it costs is not measured; a
spike that converts the `mcp` handler tests to a lighter form (e.g. parse a
raw string, or a small builder) would tell.

### Linker

- The lib test binary links in 0.8s; an integration test binary (e.g.
  `lifecycle`, 136 MB) in about 2s of its 2.9s.
- Every binary already says `Linker: LLD 23.1.1` in its `.comment` section:
  rustc 1.99 links with its bundled `rust-lld` by default on
  `x86_64-unknown-linux-gnu`. The system `ld.lld` adds nothing.
- Not measured: the V8-linked `reducers` binary of `spacetime/module-tests`,
  the heaviest link; no built copy was found to inspect.
- mold is not installed. At ~2s per binary and 34 binaries, the most mold could
  save is about 1 minute of CPU, a few seconds of wall time at 8 jobs. Not
  worth a new system dependency.

### What sccache can cache

Spike: a two-file crate at two paths in this worktree, private sccache server
(own port and `SCCACHE_DIR`), sccache 0.17.

| Build | Cached across worktrees? |
|---|---|
| workspace lib (rlib), incremental on (the dev default) | no: refused as `incremental` |
| workspace lib, `CARGO_INCREMENTAL=0`, no basedirs | no: the key holds the worktree path |
| workspace lib, `CARGO_INCREMENTAL=0`, `SCCACHE_BASEDIRS=<worktree root>` | **yes**, 100% hits from the other path |
| any test target (`--test`: lib unit tests, `tests/*.rs`) | never: refused as `crate-type` |
| clippy of a workspace crate | not cached in the spike (clippy-driver calls counted non-cacheable) |
| `bin`, `proc-macro`, build scripts | never: `crate-type` |

`SCCACHE_BASEDIRS` may be set per compile, so each agent window could carry
its own worktree root. But `CARGO_INCREMENTAL=0` is out of scope by an earlier
decision (knowledge base entry 86021), and it slows the edit-compile loop.

Consequence: **a split cannot make sccache cache the expensive steps.** The lib
test build and both clippy runs stay uncacheable whatever the crate layout.
A split pays only through:

- cargo's own fingerprints in a warm worktree (agents build tests while they
  work, so the worktree is usually warm at verify time), and
- verify building and running only the crates the branch can affect
  (`cargo test -p` / `cargo clippy -p` on the reverse-dependency closure).

### How much a split would skip

The `main` reflog gives 248 landings (each a rebase wrap-up fast-forward or a
pull). 46 touched no Rust or build input; 4 touched `Cargo.toml`,
`Cargo.lock`, `rust-toolchain.toml`, `clippy.toml` or `build.rs` and would
rebuild everything. For the 202 that touched code, the share of in-crate test
lines whose crate the landing touched, or that depends on a touched crate:

| Layout | Crates | Test lines rebuilt | Production lines rebuilt |
|---|---|---|---|
| today | 1 | 100% | 100% |
| generated `spacetime/bindings` alone | 2 | 100% | 85% |
| core+host, `tui`, rest | 3 | 85% | 85% |
| core+host, bindings, `tui`, rest | 4 | 85% | 69% |
| nine-crate layout below | 9 | **72%** | 66% |

The touched-module counts explain it. Over the last 600 commits: `mcp` 112,
`runtime` 101, `tui` 95, `dispatch` 86, `sync` 78, `spacetime` 63,
`service` 59, `setup` 52, `models` 50, `store` 48, `keybindings` 43. Work
spreads over the whole tree, and `models`/`keybindings` sit at the bottom, so
a change there rebuilds everything above.

Estimated saving per verify run at the nine-crate layout: roughly 28% of the
lib test build and of `clippy --all-targets` (scaled by lines, so ~30s of
106s is a rough figure). Test run time barely drops: `tests/` would sit in
the top crate, which 198 of 202 landings reach. The split also lets independent crates compile in parallel,
but on a machine already at load 40 to 170 that turns into little wall time:
the CPU work stays the same or grows (metadata per crate, generics instantiated
per crate).

## The nine-crate layout, if it is ever done

The graph comes from a regex over `crate::<module>` paths in production
code; crate-root items (`crate::default_data_dir`, `crate::DEFAULT_PORT`, …)
are not in it. Only a compile proves a seam. It has one cycle of 12 modules: `mcp`,
`setup`, `spacetime`, `sync`, `store`, `service`, `editor`, `git`,
`agent_tree`, `tmux`, `dispatch`, `process`. In the layout below, three edges must be cut (count of `crate::` paths in
production code); the others in the cycle fall inside one crate:

| Edge | Paths | Where |
|---|---|---|
| `process -> dispatch` | 1 | `process.rs`: `cargo_config_sets_jobs` |
| `editor -> service` | 4 | `editor.rs` |
| `setup -> mcp` | 2 | `setup/config.rs` |

| Crate | Modules | Lines (tests) | Depends on |
|---|---|---|---|
| core | `models`, `keybindings`, `editor`, `clock`, `text`, `palette`, `epic_header`, `epic_tree`, `board_event`, `backoff`, `atomic_write`, `plan`, `app_log`, `hooks`, `host_file`, `embeddings`, small leaves, test helpers | 22k (9k) | - |
| bindings | `spacetime/bindings` (generated) | 23k (0) | - |
| host | `process`, `tmux`, `git`, `keep_awake` | 8k (4k) | core |
| tui | `tui` | 66k (43k) | core, host |
| agent_tree | `agent_tree` | 15k (9k) | core, host |
| store | `sync`, `store`, `spacetime` | 31k (28k) | core, host, bindings |
| app | `service`, `dispatch`, `setup`, `feed` | 56k (38k) | core, host, store, agent_tree |
| mcp | `mcp` | 38k (28k) | app and below |
| top (`dispatch-tui`) | `runtime`, `startup`, `store_connection`, `cli`, `main` | 32k (20k) | all |

Costs:

- **Path rewrites stay small** if each crate root re-exports the crates below
  it as modules (`pub use dispatch_core::models;`), so `crate::models::Task`
  keeps compiling. Without that, `crate::models` alone has 2,918 uses.
- **Visibility.** 437 `pub(crate)` items; those used across a new crate
  boundary become `pub`, and `dead_code` no longer sees whether they are
  used. That weakens the no-features clippy run's dead-code catch (the reason
  it exists, `scripts/gates.sh`).
- **Test helpers.** `#[cfg(test)]` helpers used from another module
  (`MockProcessRunner`, `Store::open_in_memory`, `test_tmux_window`,
  `EpicBuilder`, `Store`'s `plant_*`/`fail_next_*`, …) become
  `test-support`-feature items of the lower crate.
- **Tests that reach up.** Tests in a lower module that import a higher one
  must move up: `store` tests -> `service`; `keybindings` tests ->
  `agent_tree`, `runtime`; `dispatch` tests -> `mcp`; `spacetime` and
  `mcp` tests -> `sync` (fine only if `sync` is below them).
- **Repo-path checks.** `path::symbol` doc citations, the `check-*.sh`
  scripts, `tests/module_layering.rs` and the ten `CARGO_MANIFEST_DIR`
  readers all assume one `src/`. Keeping files where they are with
  `[lib] path = ...` avoids moves: a spike rooted two crates in one `src/`
  (`low/Cargo.toml` with `path = "../src/low_root.rs"` declaring
  `mod models;`), and the upper crate's `pub use low::models;` kept
  `crate::models::Task` compiling. Each file must belong to one crate only.
- **Snapshots.** 71 insta snapshots encode the crate and module path in their
  name; each must be `git mv`ed (knowledge base entry 32777).
- **Workspace plumbing.** `[lints.clippy]` -> `[workspace.lints]`;
  `clippy.toml` per crate or at the root; verify, the pre-push hook, CI and
  coverage all gain `--workspace`. `build.rs` (`plugin/` rerun) and
  `include_dir!` of `plugin/` move with `setup`; `test-support` and the
  `dispatch-spacetime-module` dependency move with `sync`.
- **Merge risk.** Moving most files under `src/` collides with every open
  branch; it would have to land in one quiet window.

### The verify rule a split would need

verify would run `cargo test -p` and `cargo clippy -p` on the crates the
branch touched plus everything that depends on them (from `cargo metadata`).
The rule "skip a step only when the branch cannot change its result" holds
only if every input of a skipped crate's tests is known. A full run is forced
when the branch changes `Cargo.toml` (any crate's), `Cargo.lock`,
`rust-toolchain.toml`, `clippy.toml`, `build.rs`, `plugin/`, or any file a
test reads at run time outside its own crate (the `CARGO_MANIFEST_DIR`
readers: `README.md`, `docs/`, `docs/specs/`, the module schema). That
list has to be kept by hand, which is the weak point.

## Moving in-crate tests out instead

Moving the tests under `src/` into `tests/` or a test crate would not make
them cacheable: a test target is never cached by sccache. What it would save
is the second pass over production code: the lib test unit recompiles all
production code with `cfg(test)` (lib 49s, lib test 106s in one build), and
`clippy --all-targets` checks it twice. The cost is high: there are 346 test files under
`src/`, and 363 files use `use super::*`, so most reach private items. Each such item
becomes `pub` or a `test-support` item, which weakens the dead-code gate and
works against the rule that main code must not exist only for tests. Not
recommended.

## Side findings

- Every dispatched agent's lib test build pays ~53s of macro expansion (under
  load); `json!` in `src/mcp/` tests is the biggest single source.
- sibling sjoerd (#99717) works on the four compiles of the crate; this design
  does not count that saving.
