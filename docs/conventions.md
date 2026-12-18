# Code Conventions

## Rendering purity

Code under `src/tui/ui/` must be pure: it reads `App` and shared helpers, writes ratatui buffers, and does nothing else.

**Allowed:**
- Immutable reads of `App` fields and shared helpers from `src/tui/ui/shared.rs` and `src/palette.rs`
- Writes to the ratatui `Buffer` / `Frame` passed in by the caller
- Pure formatting (`format!`, `truncate`, span construction)

**Forbidden:**
- Database access (no `self.db`, no `Store::*`, no `rusqlite`)
- File I/O (`std::fs`, `std::io`, `tokio::fs`)
- Process spawning (`std::process::Command`, `tokio::process`)
- Async runtime calls (`tokio::*`, `block_on`, channel sends/receives)
- MCP calls or network I/O
- `unwrap()` / `expect()` / `panic!` on data the render layer can't control — render must never crash the TUI on bad input

**One narrow exception:** a guarded `unreachable!()` in a match arm is acceptable when an upstream filter/type already rules that arm out — e.g. `src/tui/ui/kanban/columns.rs` matches on `ColumnItem` after a prior pass has stripped `EpicHeader`/`SubstatusLabel`/`OrphanSeparator` variants, so those arms can't be hit. This differs from an unguarded `unwrap()`: the invariant is upheld by code the reader can point to, not by hoping the data is well-formed. This exception is render-only — MCP handlers and `src/tui/input.rs` must never panic, guarded or not, since their inputs (MCP args, keystrokes) aren't invariant-checked upstream the way render's `App` state is.

If a render path needs data that isn't on `App`, compute it in the runtime/update layer and stash the result on `App` before rendering — do not reach for it from `src/tui/ui/`.

### The two panic sites layout arithmetic hides

"No `panic!`" is easy to read as "no explicit `panic!` call", but overlay sizing reaches the same place through two ordinary-looking expressions. Both were live in the repo-filter overlay (now `src/tui/ui/kanban/popups/board_filter.rs`) and the help/reparent overlays until task #4213, and neither is caught by clippy or by the 120×40 snapshot tests — only by rendering at a small size.

1. **`x.clamp(lo, hi)` panics when `lo > hi`.** Popup heights are written as `wanted.clamp(MIN, area.height - 4)`, which is fine until the terminal is short enough that `area.height - 4 < MIN`. Write `wanted.clamp(MIN.min(ceiling), ceiling)` — the ceiling wins on a board too small for the floor.
2. **`Frame::render_widget` does no clipping.** It hands the rect straight to the buffer, and `Clear` writes every cell it is given, so a widget rect extending past the frame panics with `index outside of buffer`. Any overlay whose size has a *floor* (the help overlay's is 25 rows) will exceed a short terminal. `shared::open_overlay` intersects with `frame.area()` for exactly this reason, and `shared::centered_rect` caps to its parent — route new overlays through them rather than hand-rolling `Clear` + `block.inner()`.

Test it with a render at a board smaller than the floor, e.g. `every_overlay_survives_a_board_shorter_than_its_own_minimum` in `src/tui/tests/rendering/palette_and_frames.rs`. A layout helper extracted as a plain function (`filter_layout` in `src/tui/ui/kanban/popups/board_filter.rs`) also makes the arithmetic unit-testable without a `Frame`.

## Single-line text-field caret

Every `InputMode` that types free text into `InputState.buffer` (task/epic title,
work-package title and rename, display name, base branch,
repo-path & quick-dispatch query) shares one caret model:

- `InputState.caret` is a **character** index into `buffer` (count of chars left
  of the caret), invariant `0..=buffer.chars().count()`. It is never a byte
  offset — conversion happens only at the edit/render call sites.
- All caret arithmetic lives in `src/tui/text_caret.rs` (pure, unit-tested):
  `insert`, `delete_before` (Backspace), `delete_after` (Delete), `move_left`,
  `move_right`, `word_left`/`word_right` (a word is alphanumerics and `_`;
  whitespace and punctuation are boundaries), `home`,
  `end`, `byte_offset`. Handlers call these; they never `buffer.push`/`pop`.
- **Every** write to the buffer goes through `InputState::set_buffer` (lands the
  caret at the end — natural for editing a prefilled value) or
  `InputState::clear_buffer` (caret to 0). Never assign `input.buffer` directly,
  including in tests — a direct assignment leaves the caret stale at 0 and the
  next Backspace/insert misbehaves.
- Key routing for caret motions is rows in the keybinding table: `text_backspace`,
  `text_delete_forward`, `text_cursor_*` in the text-field and quick-dispatch
  namespaces, run by `run_text_edit` in `src/tui/input/table.rs`. They have
  `records_usage` false, like typed characters. `Ctrl+←/→` are the default
  word-motion keys; `Alt+←/→` and readline `Alt+B`/`Alt+F` are the
  modifier-free fallback for tmux without `xterm-keys`. A Ctrl/Alt press with no
  row does nothing and is never typed as a character.
- No handler needs to flag a caret move as render-worthy: `handle_key` ends with
  an unconditional `self.dirty = true` (`src/tui/input.rs`), so every keystroke
  schedules a redraw. The earlier opt-in dirty detector had to snapshot
  `input.caret` explicitly or the frame was skipped and the caret didn't visibly
  move — see the "Render dirty flag (fail-open)" bullet in
  `docs/architecture.md` for why that was replaced.
- Rendering uses `ui::caret_line`, which draws the caret as a reversed block cell
  and horizontally scrolls long values so the caret stays visible.

`SearchTasks` (`search.query`) uses a separate buffer and is intentionally not on
this shared caret yet.

Two deliberate limitations: the caret is a Unicode scalar (`char`) index, so a
move/delete can split a **grapheme cluster** (combining accents, ZWJ emoji) —
never a UTF-8 codepoint, so no panic, just a possible visual glitch for exotic
input. And word motion (`word_left`/`word_right`) treats only alphanumeric/`_`
as word chars, so punctuation and path separators (`/`, `-`, `.`) are word
boundaries — `Ctrl+←/→` steps through path segments, which is the point.

## Unreadable values are shown, never defaulted

Never `panic!` (or `unwrap()`/`expect()`) on a value read from the store, a git command or a file another process wrote: a poisoned row must not kill the TUI. Never default it either. A value this build does not understand (an enum value a newer binary wrote, a malformed timestamp, a git status letter, a corrupt file) is an error that someone sees, not a fallback.

**Field level.** An unknown enum value fails its row; no column defaults to a fallback variant (`docs/specs/core.allium`, "Storage Boundary Validation"). The one named exception is a malformed `tmux_window`, which reads as no window. Outside the store the same holds: an unknown git record fails the agent tree's query, which then keeps its last good tree under a notice; a corrupt open-set file is a notice in the diff pane; an unknown feed signal rejects the emission.

**Row level.** The board's rows arrive from the subscription (or from the in-memory store a test handle owns) and are decoded in `src/sync/decode.rs`:

- **A row that fails to decode is left out, listed and counted.** The `upsert_*` calls in `src/sync/rows.rs` pass the failure to `drop_undecodable` (`src/sync/decode_support.rs`), which warns and bumps the counter below, and record the row in the board's unreadable list. The orchestration tables are decoded on read and listed the same way. `SharedRows::unreadable_rows` answers the whole list; the board shows its count on the top row and MCP list reads name its rows (`docs/specs/observability.allium`: `BulkReadSkipsUndecodableRow`, `UnreadableRowsIndicator`, `UnreadableRowsAreNamed`). One corrupt row costs one card, not the board, and never goes unseen.
- **A read that names one row says why it cannot answer.** A task or an epic by id answers "in the store but this board cannot decode it" (`ReadByIdReportsAnUndecodableTask`, `service::epic_missing`); an orchestrator by name, an epic's switch and a task's ready mark return an error the same way (`ReadByKeyReportsAnUnreadableOrchestrationRow`). Their store reads return `Result<Option<_>>`: never collapse that to `Option`, because "none" is the answer that refuses an orchestrator's writes or reads an epic as switched off.
- **A left-out row never drives a kill or a delete.** Code that destroys something because a row is absent first asks `unreadable_rows` for the kinds it read, and holds off while any is listed (`AnUnreadableRowDrivesNoDestructiveAction`). The orchestrator tick is the case today (`src/runtime/orchestrator_runner.rs`).

**Decode-fallback counter:** every row dropped by `drop_undecodable` and every malformed `tmux_window` bumps a process-wide `AtomicU64` exposed as `crate::sync::decode_fallback_count()`. The value is included in the `tracing::warn!` (`count=N`) so the warns are greppable in aggregate. It is monotonic and never reset — assert on deltas, since the test suite shares one process.

## Border parsing

Untrusted inputs — MCP JSON-RPC arguments, editor output, feed-script JSON, plan files — must be parsed into typed domain enums **at the boundary**. Business logic should never see raw `serde_json::Value` or `String` for fields that have a typed shape.

- MCP handlers in `src/mcp/handlers/` parse to typed `*Args` structs (with serde derives) before calling into the service layer.
- Feed scripts produce `FeedItem` JSON which is parsed into the typed struct in `verify-feed` and at runtime ingest.
- Plan files are parsed by `src/plan.rs` into a typed plan structure.

Parse failures must surface to the caller as a `ServiceError::Validation` (or `-32602` at the MCP layer). Silent fallback to a default value is forbidden — if the input is invalid, the caller needs to know.

## `FieldUpdate` — nullable string fields

`FieldUpdate` (`src/service/mod.rs`) replaces the `Option<String>` + empty-string sentinel anti-pattern for fields that need three states: "don't touch", "set to value", "clear to NULL":

```rust
pub enum FieldUpdate {
    Set(String),  // set the field to this value
    Clear,        // set the field to NULL
}
```

Used in `UpdateTaskParams` for `worktree`. When adding a new nullable string field to `UpdateTaskParams`, use `Option<FieldUpdate>` rather than `Option<Option<String>>`. `tmux_window` used to be one of these and no longer is — see `TmuxWindowUpdate` below.

**When to use:** if the caller can clear the field to NULL (nullable column, user-clearable), use `FieldUpdate`. If the field is non-nullable or the update path only ever sets a value, use a plain `String` (or `Option<String>` to mean "don't touch / set"). Reserve the three-state pattern for genuinely tri-valued updates.

## `UrlUpdate` — the typed-URL sibling of `FieldUpdate`

The task URL is **not** an `Option<FieldUpdate>`. Because the URL and its type are always set together, `UpdateTaskParams.url` is an `Option<UrlUpdate>`, where `UrlUpdate` (`src/service/mod.rs`) carries a whole `TaskUrl` (`src/models/url.rs`) rather than a bare `String`:

```rust
pub enum UrlUpdate {
    Set(TaskUrl),  // set url + url_type together
    Clear,         // set the field to NULL
}
```

It mirrors `FieldUpdate` (same three-state semantics, same `Some(Some(_))`/`Some(None)`/`None` bridge to the DB patch) and is consumed in `src/service/tasks/crud.rs`.

**When `UrlUpdate` vs `FieldUpdate`:** use `UrlUpdate` for the typed task URL specifically — it keeps `url` and `url_type` in lockstep (e.g. `crud.rs` inspects `UrlUpdate::Set(u) if u.is_pr()` to drive PR-specific behaviour). Use `FieldUpdate` for plain nullable *string* fields. The distinction is not compiler-flagged: a contributor who assumes the URL uses `FieldUpdate` will not get a type error pointing them here, so reach for `UrlUpdate` whenever the field is the task URL.

## `TmuxWindowUpdate` — the typed-window sibling

`UpdateTaskParams.tmux_window` is an `Option<TmuxWindowUpdate>` for the same reason `url` is an `Option<UrlUpdate>`: the field is not a plain string. `TmuxWindowUpdate::Set` carries a `TmuxWindow` (`src/models/tmux_window.rs`), so a repo path, a branch name or a half-typed window name is a compile error rather than a target tmux resolves by *prefix* onto some other task's window. Read that type's doc comment before touching this — it explains which two strings it excludes and why.

The DB boundary is where it becomes text again: `TaskPatch.tmux_window` is `Option<Option<&TmuxWindow>>`, serialised with `as_str()`, and read back through `tmux_window` (`src/sync/decode.rs`), which soft-fails a malformed stored value to `None` rather than failing the row.

## `TaskPatch` / `EpicPatch` — double-Option in the DB layer

`TaskPatch` and `EpicPatch` (`src/store/mod.rs`) use `Option<Option<T>>` for nullable fields — the DB-layer equivalent of `FieldUpdate`:

| Value | Meaning |
|-------|---------|
| `None` | Don't touch this field |
| `Some(None)` | Set the field to NULL |
| `Some(Some(v))` | Set the field to `v` |

The service layer bridges the two patterns before writing a patch: `FieldUpdate::Set(v)` becomes `Some(Some(v))` and `FieldUpdate::Clear` becomes `Some(None)`. When adding a new nullable field, use `FieldUpdate` in `UpdateTaskParams`/`UpdateEpicParams` and double-Option in the corresponding patch struct.

**`TaskPatch` is `TaskPatch<'a>` — it borrows its string arguments.** That is invisible at
most call sites (`TaskPatch::new().status(s)` needs no annotation) but it blocks the obvious
way to share patch-building between two branches: a closure `|p: TaskPatch| -> TaskPatch`
cannot name the higher-ranked lifetime and fails to compile with "lifetime may not live long
enough". Either build one patch up front and add the branch-specific fields conditionally, or
use a free function with an explicit `<'a>` — as `build_task_patch` in
`src/service/tasks/validators.rs` does.

### updated_field_names — same pattern, same reason

`UpdateTaskParams::updated_field_names` (`src/service/tasks/params.rs`) and
`UpdateEpicParams::updated_field_names` (`src/service/epics.rs`) use the identical exhaustive
destructuring, and for a load-bearing reason: `has_any_field()` is defined as
`!updated_field_names().is_empty()`, and both `task_update` and `epic_update` reject the whole
request with `"At least one field must be provided"` when it returns false. Omit one entry and
an update that sets *only* that field is refused — with a message saying the opposite of what
happened. Adding a field without naming it in the pattern is a compile error; naming it without
listing it produces an unused-binding warning (a hard error under `-D warnings`).

What the compiler *can't* catch is a wrong name — listing `"title"` against the `description`
field compiles cleanly. That is the gap the `*_every_field_covered` unit tests fill: each sets one
field and asserts `updated_field_names()` returns exactly that name. Keep them in sync when adding
a field; they are not redundant with the destructuring.

## DB trait narrowing — take the narrowest sub-trait you need

`TaskStore` (`src/store/mod.rs::TaskStore`) is the whole store — every member trait, plus the read bundle so the upcast to `Arc<dyn TaskReadStore>` stays available. New consumers should hold the narrowest sub-trait they actually call:

| Consumer | Holds |
|----------|-------|
| `TaskService` | `Arc<dyn TaskStore>` (write + read — its dispatch prologue needs the read bundle; see below) |
| `EpicService` | takes one `Arc<dyn TaskStore>` and narrows it to `Arc<dyn TaskAndEpicStore>` (write) plus `Arc<dyn LearningStore>` (its repo-group cleanup's learnings write), so the two cannot be different stores |
| `McpState`, `TuiRuntime` | `Arc<dyn TaskReadStore>` (no task/epic mutations — see caveat below) |
| `FeedRunner`, `TuiRuntime::feed_db` | `Arc<dyn TaskStore>` (write — sanctioned feed-mutation consumers) |

The three services are built once per process, as `service::Services` (`src/service/services.rs`). The board builds one set in `TuiRuntime::bootstrap` and hands it to both the TUI runtime and the MCP server (`mcp::serve_on` → `McpState::with_services`); `McpState::new` builds its own only for a server that is not the board's, which in practice means tests.

`Arc<dyn TaskStore>` coerces to any narrower trait object at call sites via Rust's trait-object upcasting (stabilised in 1.86). If you need to split a wide `Arc<dyn TaskStore>` into a narrower one, use a typed `let` binding: `let d: Arc<dyn EpicCrud> = task_store_arc.clone();`.

## The store seam — retired, and where reads and writes go instead

Phase 3 of the SpacetimeDB migration split the `*Store` traits into a
`SharedDomainStore` half (rows every host sees) and a `LocalStore` half (this
machine's own), so a second backend could implement one of them. Phases 9–11
moved settings, the knowledge base and usage to the shared side, and Phase 12a
(task #4916) made the store mandatory — so there is one backend, nothing for a
seam to separate, and both umbrella traits are gone. `TaskStore`
(`src/store/mod.rs::TaskStore`) is the one complete store, and its doc comment is
the single home for which table is reached through which member trait — don't
restate the list here.

**Where a call actually goes is a property of `Store`'s methods, not of
the traits.** `Store` (`src/store/mod.rs::Store`) is the one implementation of
every store trait, and it sits directly on the shared store's two halves —
there is no routing layer or port trait between them (task #40967):

| Part (a `Store` field) | Type (`src/sync/`) | Serves |
|---|---|---|
| `rows` | `SharedRows` | every read: tasks, epics, repo config, subscriptions, settings, learnings, usage, retired feed items |
| `caller` | `ReducerCaller` (`SdkReducerCaller` in production) | every write, encoded by `sync::encode` |
| `host_file_dir` | — (`src/host_file/mod.rs`) | the identity: `HostStore`, `IdentityCredentialStore` |

The trait implementations live in `src/store/queries/<domain>.rs`. A read is a
query on `rows`; a write encodes its row and makes one reducer call. Every part
is required by `Store::new`, so there is no half-built handle and no "no store
attached" error. **There is no local fallback and no SQLite** (task #36865);
tests use `Store::open_in_memory()`, the same `Store` over an in-memory
`ReducerCaller` that runs the module's own reducer logic. A new shared read or
write is its trait method and its body in `src/store/queries/` — and a reducer
on `ReducerCaller` for a write. `every_store_mutation_reaches_the_transport`
(`src/store/tests/over_sync/writes.rs`) calls every write once and fails when one sends
nothing.

**Never shared:** the user identity (`HostStore`) and its credential
(`IdentityCredentialStore`). They are this install's own and stay on this
machine (`host.allium`), in `host.json` in the data directory
(`src/host_file/mod.rs`; task #16755). `Store::open_in_memory()` gets a
temporary data directory holding a host file.

**Some reads are done in Rust because a subscription cannot express them.**
`usage_read` (task #4915) groups and counts rows, which no subscription's
`WHERE` clause can do. It is served on demand by the module's
`own_usage_summary` procedure (task #98756), not by a view or a standing
subscription: a view over usage re-runs on every recorded event.
`usage_events` has no spec: it is append-only telemetry with no
user-observable rule beyond "recorded". `ingest_feed` drops closed retired items
itself; the per-step reducers it replaced are gone.
<!-- allow-phantom-symbol: removed reducer, named here only as history -->
(A `create_retired_feed_item` reducer once existed as a second, direct-call
write path, but every real retirement goes through `delete_task`/`delete_epic`/
`batch_delete` or the migration itself, so it had no production caller and was
removed — `retire_feed_item` inside the module is the shared helper those four
call into.)

**A rule that touches two tables still takes two handles, not one wider
trait.** `EpicService` holds `Arc<dyn TaskAndEpicStore>` *and*
`Arc<dyn LearningStore>`, because deleting an empty `RepoGroup` sub-epic
re-scopes its learnings first. The trait-per-table split outlived the
shared/local one: a consumer should still hold the narrowest traits it calls.

**Send the write and let the store refuse it.** A board-side service does not
refuse a store write because the id is missing from the board's local snapshot
(`rows`). The snapshot lags the store, so that check refuses writes the store
would accept. Send the write and show the store's refusal; read the snapshot
only for names in messages. The operator confirmed this for the admin workspace
writes.

**A write built from the board's copy sends every pointer it holds.**
`PersistFields::from_task` (`src/tui/commands/task.rs::PersistFields`) carries
the copy's worktree, host, URL, sort order and done time, and the store takes
them all. A write meant to change one thing drops the others explicitly, as
`PersistFields::detaching` does, or a stale board copy overwrites newer store
values.

**Compare a store stamp only with another store stamp.** A time the module
takes from its own clock (`spacetime/module/src/support.rs::now`) is never
compared with the board's clock. The in-memory twin keeps its own clock
(`docs/specs/spacetime-memory-store.allium`) and the store stamps whole
milliseconds, so such a comparison passes or fails by chance. Compare it with
another store stamp, or order by log entry id. Some columns hold a time the
board sent, such as a create's stamps; those are on the board's clock already.

## Service trait narrowing — `Arc<dyn TaskServiceApi>` / `Arc<dyn EpicServiceApi>`

Parallel to DB trait narrowing, the service layer exposes these traits in `src/service/api.rs`:

| Trait | Production impl | Where held |
|-------|----------------|------------|
| `TaskServiceApi` | `TaskService` | `TuiRuntime::task_svc`, `McpState::task_svc` |
| `EpicServiceApi` | `EpicService` | `TuiRuntime::epic_svc`, `McpState::epic_svc` |
| `LearningServiceApi` | `LearningService` | `TuiRuntime::learning_svc`, `McpState::learning_svc` |
| `WorkPackageServiceApi` | `WorkPackageService` | `McpState::work_package_svc` (and `Services::work_packages`) |

Consumers that call task or epic operations should hold `Arc<dyn TaskServiceApi>` / `Arc<dyn EpicServiceApi>` rather than the concrete struct. This lets unit tests inject a mock service without a real database — construct `McpState` directly (all fields are `pub` or `pub(crate)`) and pass a custom `Arc<dyn TaskServiceApi>`.

### Two things that must agree: make them one definition before you assert they match

The seam macros below are one instance of a general preference in this repo.
When two places must name the same value, the first move is to make it *one*
definition that both expand — not two definitions plus a test asserting they
are equal. A test says "these agreed when CI last ran"; a shared definition
says "there is nothing here that could disagree", and it deletes the test.

`src/claude_paths.rs` is the second instance, and the awkward one, because the
two consumers want different shapes: a shell-literal `const` on one side
(assembled with `concat!`) and `Path::join` calls on the other. `macro_rules!`
bridges that — `concat!` accepts literals and macro expansions but **not** a
`const` item, which is the whole reason those are macros. Reach for the same
trick when a value has to appear both inside a compile-time string and as
ordinary Rust.

Two caveats that came out of building it:

- **Keep both sides pinned to hand-written expectations.** Sharing the
  definition stops the halves drifting; it does not stop the shared value being
  wrong. Expectations derived from the same tokens as the code agree with
  themselves no matter what, so write them out.
- **Delete the binding test once the definition is shared.** A test comparing
  two things built from one token is a tautology wearing the costume of
  coverage, which is worse than no test.

### Each seam is declared once — edit the spec macro, not the impls

Every seam's signature list lives in exactly one place: a `macro_rules!` *spec* macro in `src/service/api.rs` (`task_service_api!`, `epic_service_api!`, `learning_service_api!`). A spec macro takes the name of an *emitter* macro and replays its signature list into it, so trait, impl, and mock scaffolding are all generated from the same tokens and cannot drift:

| Emitter | Generates |
|---------|-----------|
| `service_api_trait!` | the `#[async_trait]` trait declaration |
| `service_api_delegate!` | the production impl, delegating via UFCS (`TaskService::method(self, …)`) so the inherent methods are not shadowed |
| `service_api_stub_trait!` | a test-only `*ServiceApiStub` trait whose methods all default to `panic!("… is not mocked")` |
| `service_api_stub_bridge!` | `impl <Api> for <MockType>`, forwarding every method to that mock's stub-trait impl |

**Adding or changing a method** means editing one signature list. Types there are fully qualified (`$crate::models::TaskId`, …) because `macro_rules!` resolves type paths at the *call site*, and mocks in other modules invoke the same spec macro.

**Removing a method is not symmetric with adding one — delete it from the spec macro's list in the same change, not just the inherent method.** `service_api_delegate!`'s body is `$Concrete::$method(self, …)`, a UFCS call. If the inherent method is deleted from `impl TaskService` but the entry stays in the spec macro's list, that UFCS call no longer has an inherent method to bind to — but the trait method the same macro invocation is generating *is* in scope in `api.rs`, so Rust silently resolves the call to itself. The result compiles cleanly (`cargo build --lib` shows no error) and only diverges at runtime, as unbounded recursion the first time anything calls it. Caught here only because a stale test call site (`svc.validate_send_message(...)`) produced a "method not found on `TaskService`, but the trait provides it" compiler hint — which is the signal to check the spec macro's list next, not just the inherent `impl` block.

**Writing a mock**: implement the `*ServiceApiStub` trait, override only the methods the test exercises, then bridge it onto the real seam:

```rust
#[async_trait::async_trait]
impl crate::service::TaskServiceApiStub for MockTaskService {
    async fn list_tasks(&self, _: ListTasksFilter) -> Result<Vec<Task>, ServiceError> {
        Ok(self.tasks.clone())
    }
}

crate::task_service_api!(service_api_stub_bridge, MockTaskService);
```

Unmocked calls panic rather than silently returning a default, and a new seam method no longer breaks unrelated mocks with `E0046`. Stub traits are generated for `TaskServiceApi` and `LearningServiceApi` (the seams with mocks); add a `#[cfg(test)] <spec>!(service_api_stub_trait);` line in `api.rs` when another seam needs one.

**`LearningServiceApi` injection is complete.** `src/service/api.rs` exports `LearningServiceApi` and a `MockLearningService` (test-only, an empty `LearningServiceApiStub` impl, so every method panics). Both `TuiRuntime` and `McpState` hold `learning_svc: Arc<dyn LearningServiceApi>`, constructed once at startup. Tests that do not exercise learning operations use `MockLearningService`; tests that need real learning behaviour (e.g. the `src/mcp/handlers/tests/learnings.rs` handler tests, and the stale-sweep test in `src/runtime/learnings.rs`) inject `Arc::new(LearningService::new(db, emb_svc))` directly.

## Service layer is the mutation boundary

Reading through `state.db` directly is fine — list, get, and other queries have no side effects beyond the read. **Mutations are different: task and epic writes go through `TaskServiceApi` / `EpicServiceApi`, not `state.db` directly.** The service layer owns the invariants that a bare DB write would skip — most importantly epic-status recalculation (see below).

**This boundary is now compiler-enforced.** `McpState.db` and `TuiRuntime.database` are typed `Arc<dyn store::TaskReadStore>`, not `Arc<dyn store::TaskStore>`. `TaskReadStore` exposes the task/epic **read** surface (`TaskRead` + `EpicRead`) plus the settings/learning/usage stores, but **not** `TaskCrud`/`EpicCrud`. So `state.db.patch_task(...)` (or `create_epic`, `set_task_epic_id`, …) from a handler is a **compile error**. A `compile_fail` doctest on `TaskReadStore` (`src/store/mod.rs`) locks this in. <!-- allow-phantom-symbol: compile_fail is a rustdoc attribute, not our symbol -->

**The name is scoped on purpose.** `TaskReadStore` seals **task/epic** writes only, not every write — settings/learning/usage writes stay reachable through it (see the caveat below). The old name `ReadStore` implied read-only-everything, which was a misnomer; the `Task` prefix makes the guarantee honest.

How the seam works:

- `TaskCrud: TaskRead` and `EpicCrud: EpicRead` — each CRUD trait splits into a read super-trait plus the mutating methods. `Store` implements both halves.
- `TaskReadStore: TaskRead + EpicRead + RepoConfigStore + HostStore + SettingsStore + IdentityCredentialStore`, and `TaskStore: … + TaskReadStore`, so a write-capable `Arc<dyn TaskStore>` upcasts to `Arc<dyn TaskReadStore>` for free at construction.
- Services keep their write handles (`TaskService` holds `Arc<dyn TaskStore>`, `EpicService` holds `Arc<dyn TaskAndEpicStore>` plus `Arc<dyn LearningStore>`), built from the still-write-capable `Arc<Store>` / `deps.db`.

Settings/learning/usage writes remain reachable through `TaskReadStore` on purpose: they carry no cross-entity invariant, so sealing them would add churn without protecting anything.

**Sanctioned direct-mutation consumers** (they manage their own invariants and hold a write-capable handle, exactly like the feed subsystem):

- `FeedRunner` (`src/feed/`) — holds its own `Arc<dyn TaskStore>` and relies on the module to recalculate.
- `TuiRuntime::feed_db` — a write handle reserved for the manual `exec_trigger_epic_feed` path (the TUI's version of a feed tick).
- Startup / CLI paths (`runtime::bootstrap`, `src/setup/`, `src/main.rs`) — use a concrete `&Store` / `Arc<Store>` before the read-only narrowing applies.

  The sanction is a fallback for startup wiring, **not** a licence for CLI subcommands to skip the service. CLI handlers that mutate tasks route through `TaskService` like their siblings: `cmd_plan` (`src/main.rs`) → `src/cli/commands.rs::attach_plan` → `TaskService::attach_plan`. The `hook-*` subcommands and `pr-gate` are not on this list because they mutate nothing themselves — they post to the running board, which routes through the service on their behalf (`src/mcp/handlers/hooks.rs`). When adding a new `cmd_*` that writes a task/epic, add (or reuse) a `TaskService`/`EpicService` method rather than calling `Store::patch_task` on the concrete handle.

Tests seed fixtures via the `#[cfg(test)]` write accessors `McpState::db_write()` / `TuiRuntime::db_write()`, which are invisible to production handler code.

## Epic recalculation invariant

Any code that changes a task's **status** or its **epic linkage** (`epic_id`) must recalculate the affected epic(s). New or reopened work reopens a closed ancestor. By default, finishing the last task leaves the epic in Backlog. An ephemeral epic closes when all its direct children are done and it has at least one child.

The SpacetimeDB module does this itself (`store-split.allium` X3): `patch_task`, `patch_epic`, `create_epic`, the hook-event reducers, `close_task` and every request reducer recalculate the affected epic chain in their own transaction, so the board calls nothing. A new module reducer that changes a task's status or epic linkage must recalculate in the same transaction, and when a task moves between epics both the old and the new parent.

## Allium: expressing "on leaving state X"

<!-- allow-phantom-symbol: transitions_from is the Allium keyword that does NOT exist; naming it is the point of this section -->
Allium has `transitions_to` (and `becomes`) but **no `transitions_from`** — a rule keyed on
"whenever a task leaves running" is not expressible, and `allium check` rejects the syntax.
Nor can you read the pre-state inside `ensures`: an `if` there sees the *resulting* state, so
`ensures: if task.status = running: …` alongside `ensures: task.status = review` is always
false.

Two constructs cover it, and both are in `tasks.allium`:

- Bind the pre-state in the rule's `let` block — `let was_running = task.status = running` —
  then guard on the binding (`MoveTaskForward`, `MoveTaskBackward`, `ConfirmDone`). Each rule that
  performs the transition states the obligation itself.
- Tie those per-rule clauses together with an entity-level `invariant` using `implies`
  (`PendingStopOnlyWhileRunning` on `core/Task`), so the shared property has one home even
  though its enforcement is stated per rule.

Expect the duplication: it is the language's shape, not a smell to refactor away.

## Writing the Allium specs

The specs' own rules for tense and actors are in `docs/specs/core.allium` ("How these specs are written"). These are the modelling conventions on top of them.

- **An `ensures` clause leaves untouched fields out.** The right-hand side of an assignment already reads the pre-rule value, so `x = x` and `x = unchanged` say nothing: delete them. A condition on an old value becomes a `let` before `ensures`, as in the section above. Where a rule must pass on the value a change produces (a fold that saves the new set of folded epics), name it with a black-box function rather than reading the field after the change.
- **Render and cascade events are not triggers nobody emits.** Model a "the card was rendered" or "the linked item went away" event as a derived value, a `becomes`/`transitions_to` trigger or an invariant. A trigger with no emitter is a claim the toolchain cannot check.
- **A value that lives in code is a config entry, not a literal.** Write a version constant or a limit as a config entry whose default is a black-box function call, and cite the code constant in its comment (`rules_version` in `docs/specs/sync.allium` cites `spacetime/module/src/rules.rs::RULES_VERSION`). A literal has to be kept in step by hand, and `sync.allium` once held a rules version of 9 while the code was at 45. Other specs cite the config name, so the default can change without touching them.
- **An MCP tool's trigger keeps the tool's wire argument names.** `McpEpicCreate(…, parent_epic_id?)` in `docs/specs/epics.allium` uses the argument name even though the entity field is `Epic.parent`; only references to the entity's fields use the field name. Check a rule's parameter list against the handler's `*Args` struct in `src/mcp/handlers/`: `epic_update` takes `plan_path`, not `plan`.
- **A refactor may reshape an entity.** When a behaviour-preserving refactor gives the code a type that makes illegal states unrepresentable (parallel booleans becoming one sum type), reshape the entity to match: two exclusive boolean fields become one nullable sub-entity with variants, rules that read both collapse to one read, and rules that set one construct a variant. That is modelling, not a behaviour change, so a brief that says "if the spec must change, stop and ask" does not forbid it. Leaving the entity flat lets the spec admit states the type forbids, and the next weed run reads the new type as drift. It *is* a behaviour change, and the time to ask, when the reshape forces you to add, drop or re-target an `ensures` clause, or leaves a rule whose `requires` matches no state.
- **One owner for shared facts does not restate core's defaults.** When two specs write the same entity facts and you give them one owner, do not add `ensures` lines that restate a field default from `core.allium` (an Agent's `live_subagents = 0`, `stop_pending = false`); say it in one guidance sentence. Then check the code for unconditional writes that the removed lines covered: the dispatch claim deletes every `SubagentEntry` of the task, not only the replaced agent's (`spacetime/module/src/agent_state.rs::delete_all_subagents`), and only the dropped `RequestDispatch` ensures had said so.
- **A spec written ahead of its code goes in `docs/specs/`, in a new file.** When a design is specified now and built by later tasks, its header says it is not built yet, and the existing specs keep describing the system as it runs. The operator chose this over keeping such a spec under `docs/plans/`.
- **The spec that owns an entity is the one whose rules use it.** To decide where an entity lives, count the specs that read or write it in rules, `given` blocks or fields. A grep of every file that names it also counts comments and cross-references, and a "keep it in core, it has several consumers" argument built on such a count was overturned.
- **The split is per domain, and it stays that way.** `allium check` treats each file as its own module, so more files mean more unresolved cross-spec triggers in the `info` output, not less noise. Line count does not identify a spec that needs splitting: a long spec can be dense with constructs. Measure the longest run of lines that declares no construct instead. That prose is invisible to `allium:weed` and `allium:propagate`, and in the 2026-09-09 audit (`docs/plans/2026-09-09-4738-allium-spec-audit.md`) the two outliers were a second domain grown inside a spec whose header said it was not there. If a spec looks too big, measure that run before proposing a split, and leave a long spec alone when its constructs are dense and its Scope header still matches. Task MCP tools have their own spec while the epic and learning MCP tools stay with their domain; do not regularise that, because splitting by interface and by domain at once gives every change two homes.

## The `Store` router

`Store` (`src/store/mod.rs`) holds no data of its own and no connection: its reads answer from the connection's `SharedRows` and its writes go through a `ReducerCaller` (see "The store seam" above). Every `*Store` trait method is `async fn` and is the implementation itself, in `src/store/queries/`, not a hop to one.

**A routed call is not a transaction.** Each writer method is one reducer call, and SpacetimeDB runs a reducer to completion before the next, so a rule that must be atomic belongs in a reducer (`spacetime/module/src/`, mirrored by `src/sync/memory_caller/`), not in a sequence of port calls: two calls can be interleaved by another host's write between them. `try_record_stop`, `record_user_prompt_submit`, the claim methods and `batch_delete` are single reducers for this reason.

**A status rule goes where `patch_task` applies the status.** The board's move to Done (`ConfirmDone`, the `x` key) and its column moves are plain status writes through `update_task`/`patch_task`, not `close_task`. A rule placed only in the `close_task` reducer (`spacetime/module/src/session_request.rs::close_task`) does not cover them: in task #99068 a dispatch that `close_task` would cancel was still accepted when the operator pressed `x` mid-launch. Put a status-transition rule where the `patch_task` reducer (`spacetime/module/src/tasks_epics.rs::patch_task`) applies the status, as the phoenix respawn is (`docs/specs/tasks.allium`).

**The trait bundles do not nest the way the names suggest.** `TaskAndEpicStore` is `TaskCrud + EpicCrud` and is emphatically *not* a supertrait of `TaskReadStore`, which adds `RepoConfigStore + HostStore + SettingsStore + IdentityCredentialStore` (and more) on top of `TaskRead + EpicRead`. So a handle typed `Arc<dyn TaskAndEpicStore>` — which is what `EpicService` holds — cannot be coerced to `&dyn TaskReadStore`, and "the write store obviously covers the reads" is false. Only `TaskStore` bundles everything. Check the bounds in `src/store/mod.rs` before designing against an assumed hierarchy: this is why `TaskService`, whose `dispatch` prologue reads the settings/learning surface, holds `Arc<dyn TaskStore>` rather than the narrower write bundle its CRUD methods alone would need.

## Inline-mutation boundary

Key handlers in `src/tui/input.rs` follow two different patterns:

- **Mutate inline, return `vec![]`** — for UI-only state with no side effects (cursor position, `input.mode`, selected index, text buffer). These changes don't need to be auditable and touching the DB/processes isn't required.
- **Return a `Command`** — for anything that needs a side effect: DB write, process spawn, network call, or waking the runtime.

The rule: if you're only changing what the screen looks like without touching external state, mutate inline. If the change needs to outlast the current render cycle or involve I/O, return a `Command`.

## Board design

- **A card indicator shows its healthy state too, in its own colour.** `[ci:pass]` is green, not hidden (`CiLabelOnEveryPr` in `docs/specs/feed-scripts.allium`). Absence must mean one thing: if a hidden pass and a PR with no checks both render as nothing, the reader cannot tell "green" from "nothing ran" and stops trusting the badge. Reserve absence for "unknown".
- **A column's ordering key has three readers, not two.** The two sort sites in the column builder (hierarchical and flattened) draw with it, and the manual reorder key reads the same value off the two cards it swaps. Change the key in the sort sites alone and the reorder writes a value the column no longer reads: it persists and the card does not move, with no error and no failing test. Before changing how a column orders itself, find every reader of the key. A card ordered by state it does not own (an epic card in Done, ranked by its subtasks) cannot be reordered by hand, so decide to refuse the reorder there, as `docs/specs/board-layout.allium` does, rather than leave a key that writes and does nothing.
- **A new mark joins the ◆ family, and the operator picks its hue.** The operator prefers one shared glyph told apart by hue over a new glyph per meaning: the new-task signal and the bookmark are both ◆ (`docs/specs/board-visuals.allium`, "Bookmark"). Ask which hue a new mark gets rather than proposing one. The operator chose the bookmark's green, kept apart from GREEN's Done meaning.
- **A new way to group or browse work is a board view on the kanban.** Build it as cards you enter with Space, columns by status, and `q` to leave, as epics and work packages are. Do not build a new window, an overlay list, or a checklist with status fields of its own: that design was rejected for work packages as a return of the removed to-do list.

## Keybinding telemetry — every arm records, no-ops stay silent

Every key arm the TUI acts on records one keybinding usage event, and an arm that changes nothing records none (`KeypressRecordsFeatureUsage` in `docs/specs/observability.allium`). This is the data the periodic keybinding-pruning passes read, so the *absence* of a count has to mean "unused", not "someone forgot the push".

Adding a key arm therefore means adding its record. Use the helpers rather than hand-pushing:

- `App::dispatch_keyed(msg, action, key)` — the arm dispatches a `Message` and always takes effect.
- `App::dispatch_handler_keyed(handler, action, key)` — the arm delegates to a `handle_key_*` sub-handler that may no-op; it records only when the handler returned commands.
- `App::dispatch_prompting_handler_keyed(handler, action, key)` — as above, for a handler whose effect can be opening a confirmation: it also records when the input mode changed (`x`, `T`).
- A bare `key_event(action, key)` pushed onto the returned vec — for an arm that mutates inline (see the inline-mutation boundary above) and so has no `Message` to dispatch. Guard it behind the same condition the mutation is guarded by.

Conventions for the two fields: `action` names the *effect* (`navigate_row_down`, `close_detail`), never the key, so a rebinding keeps the history and two bindings for one effect aggregate together; one action id is one direction or one value, so no handler reads the key to decide what to do; `detail` is the key as typed, from `key_label` (`"j"`, `"Down"`, `"Esc"`, `" "`). Confirmation dialogs record both outcomes as an `<action>_yes` / `<action>_no` pair — a prompt that is nearly always declined is one worth deleting, and only the pair shows that. Text entry is not instrumented per character: only the commit and cancel of a text mode are recorded.

`dispatch_keyed` records on every press, so it is only for an arm that always takes effect. A key that can find nothing to act on goes through a handler helper or a guard, because only navigation may record without an effect (`docs/specs/keybindings.allium`, `KeyInput`). A handler that only changes local state (the selection, a fold) returns no command, so the helpers cannot see its effect: guard the arm on the handler's own predicate, as the filter's fold keys do with `filter_fold_target`. Pin each such arm with a test that the no-op press records nothing (`assert_silent` in `src/tui/tests/usage.rs`).

Because the record is one more `Command` in the returned vec, a test that asserts an exact command list must wrap the call in `without_usage(...)` (`src/tui/tests/helpers.rs`). Per-arm assertions live in `src/tui/tests/usage.rs`.

**A pruning pass computes "unused" itself.** `usage_read` returns only actions that were recorded at least once, so the unused keys are the action names the key handlers record minus the ones it returns. Judge only surfaces instrumented long enough to have a meaningful absence: a feature added in the last week or two has none. Offer the removal of a whole lightly-used feature as an option beside the per-key cuts; the TODO overlay and the archive column went that way. A feature with its own store table is a task of its own, so ask before folding it into a key cleanup.

## Intentional `let _ =`

`let _ = expr` silences the `#[must_use]` warning on a result or value. `clippy::let_underscore_must_use` is on, so outside test code every `let _ =` on a `#[must_use]` value carries `#[expect(clippy::let_underscore_must_use, reason = "...")]`, and the reason says why nothing is lost.

- **Channel sends** go through `src/notify.rs::notify` for a tokio `UnboundedSender`: a send fails only once the receiver has shut down. Oneshot, `watch` and `std` senders keep a reasoned expect at the site.

**Do not use it to discard a DB write's `Result`.** A second write that completes an entity (e.g. the follow-up `patch_epic` in `EpicService::create_epic` that applies `sort_order` / `feed_command` / `feed_interval_secs`) is part of the operation, not a "non-critical" extra: swallowing its error returns a success the caller can't trust. Propagate with `?`, and re-read (or otherwise refresh) so the returned entity reflects the write rather than the pre-patch insert result.

**A fire-and-forget write is not an exception either.** Telemetry is the tempting case: the caller genuinely does not want to await the write or propagate its failure, so `let _ = db.record_usage_event(&event).await` inside a `tokio::spawn` looks harmless. It isn't — pruning passes read the *absence* of a usage count as "unused", so a swallowed write can retire a binding that is in daily use. Detached does not mean unobserved: log the error and keep the spawn. Both usage-recording sites go through `src/service/usage.rs::record_usage_event_logged`, which awaits the write and warns on `Err` while leaving the spawn to the caller. See `UsageWriteFailureIsSilent` in `docs/specs/observability.allium`.

If you see `let _ =` and are unsure whether it's intentional, check the surrounding comment or commit message. Add a comment when adding a new one.

## `#[expect(dead_code)]`

Avoid `#[expect(dead_code)]` — dead code should be removed, not suppressed. The default answer to an unused item is to delete it.

**The one exception is a genuinely not-yet-called item in a multi-step change**, e.g. a helper landed by step N whose first caller arrives in step N+1. Here the comment-instead-of-allow advice is not available: the pre-push hook runs `cargo clippy --all-targets -- -D warnings`, so an unused item is a hard error and a comment does not make it compile. Use a **temporary expect** carrying its own justification:

```rust
#[expect(dead_code, reason = "called by <the step that wires it up>")]
pub(crate) fn cleanup_removed_feed_tasks(/* … */) { /* … */ }
```

The reason must name the specific caller that will remove the need for it. Once that caller lands the expectation is unfulfilled and the hook's `-D warnings` fails, so the step that adds the caller deletes the attribute in the same commit. An expect whose reason says only "unused for now" is the thing this section is warning against.

## Prod-vs-test LOC split

Tests live inline behind `#[cfg(test)]` blocks (or in sibling `tests/` sub-modules) in the same file as the production code. Some large files are still roughly half inline tests. If a file looks unexpectedly large, check how much of it is `#[cfg(test)]` before concluding the production code is complex.

## Test-injectable paths — never resolve `$HOME` at the point of use

Nothing may reach a real `$HOME`-derived path by calling a resolver where it needs the value. The path is resolved once, as far out as the flow goes, and passed inward. Never mutate `$HOME` itself to redirect it either (see "No `tokio::time::sleep` in tests" for the same reasoning against mutating shared process state from a test).

Which of the two shapes you want depends on *when* the value is needed.

**A `PathBuf` field on `TuiRuntime`**, for a path read after startup, by a handler. It defaults to the real path in production and a test overrides it with a tempfile. `budget_snapshot_path` (`src/runtime/mod.rs`, read by `exec_refresh_budget`) established the pattern. Test fixtures that build a `TuiRuntime` directly (`make_runtime`, `editor_runtime`) default such a field to a nonexistent path, so a test that never overrides it fails safe (read as absent, write fails) instead of silently touching the real file.

**A resolved-paths struct**, for a path needed *during* startup or setup — before any long-lived struct exists to hang a field on. A field override comes too late there, and one parameter per path grows the signature every time a new operator-owned file is discovered. `SetupPaths::resolve` and `UninstallPaths::resolve` (`src/setup/mod.rs`) established it; `StartupPaths::resolve` (`src/runtime/mod.rs`) is the startup one, carrying both the Claude config directory and the trust store, resolved once in `src/main.rs` and handed to `run_tui`. Add the next operator-owned path as a field on the existing struct, not as another parameter.

The two compose: `claude_json_path` is a `TuiRuntime` field *and* comes from `StartupPaths`, because the trust-gated `TaskCommand` arms read it long after bootstrap set it.

Getting this wrong is not a style problem. `TuiRuntime::bootstrap` resolved `$HOME/.claude` internally for a while, so every `cargo test` rewrote the developer's own Claude Code settings file. Nothing failed and nothing reported it. See docs/specs/startup.allium: OperatorConfigurationLocations, `SettingsLocationIsAnExplicitStartupInput`.

`scripts/check-home-lookups.sh` (a gate) fails on a `$HOME` lookup in non-test `src/` outside the functions `scripts/home-lookups.allow` lists. Add a function there only when it is an entry edge. A test can still reach a real file through a listed function, so before you finish, note the real file's modification time, run the suite and compare. When the outermost edge is not obvious, such as a path both a CLI subcommand and the TUI need, ask: two resolutions that disagree are worse than one lookup in the wrong place.

### `~` is expanded where a path enters, never where it is used

`crate::models::expand_tilde` takes the home directory as a parameter. Only the places where a typed path enters the system call it: the board's forms and saves (`TuiRuntime`'s home, from `StartupPaths`), `TaskService`'s create and update (its `home`), the trust check (`spawn_check_trusted`, `spawn_grant_trust`), a learning's repo `scope_ref` (`McpState`'s home) and the CLI's path arguments (`cli_home` in `src/main.rs`). Every stored repo path and worktree path is therefore already expanded, and `src/git.rs`, the dispatch adapter (`src/dispatch/`), feeds and the store use stored paths as they are. A new entry point for a typed path expands it with the home its edge was handed; a function that only reads stored paths does not.

## `unsafe`

Any `unsafe` block must have a `// SAFETY:` comment directly above it explaining why the invariant holds. Reviewer sign-off is required before merging. This policy is also stated in `AGENTS.md`.

Outside tests the tree has five, each a `libc` call the standard library has no wrapper for:

- `src/process.rs::detach_from_terminal` calls `setsid` in a pre-exec hook so every bounded child leads its own session with no controlling terminal. macOS ships no `setsid` binary, so a wrapper command would not be portable. Its tests come in a pair on purpose: `run_bounded_children_have_no_controlling_terminal` passes trivially when the test run itself has no terminal, so `run_bounded_children_lead_their_own_session` checks the session directly.
- `src/process.rs::kill_process_group` calls `killpg`, so a failure comes back as an errno the caller can tell from a group already gone, which shelling out to `kill` could not.
- `src/runtime/terminal.rs::wait_for_terminal` calls `poll` on the board's terminal, because crossterm's own wait never returns once that terminal hangs up (`startup.allium: ALostTerminalEndsTheBoard`).
- `src/spacetime/managed_store.rs::acquire` and `src/host_file/mod.rs::with_write_lock` take an advisory `flock`.

## Sub-status validation TOCTOU

`TaskService::update_task()` (`src/service/tasks/crud.rs`) reads the existing task to validate the requested sub-status before applying the patch. This is a TOCTOU window: a concurrent MCP call could change the task status between the read and the write. This is intentional and accepted — simultaneous status changes from two agents on the same task are considered a user error, and the window is too small to be worth a transaction-level fix.

## Hook writes: decide in the statement, and order by event time

Claude Code hooks used to be separate `dispatch` processes, each opening the database, so the writer connection's serialisation bought nothing across them. They now deliver to the board (`HookDelivery` in `docs/specs/agent-health.allium`) and the writes are serialised by one connection again. Both rules below survive that, because neither was only about processes: a hook's *arrival order* at the board is still whatever the agent's session produced, so a `get_task` snapshot taken before a decision can still be stale by the time the write lands. The second is the one that is easy to miss.

**Decide in the statement.** A hook write whose outcome depends on task state puts that state in its own `WHERE` and reads the rowcount, rather than branching on a prior read. `try_record_stop` and `record_user_prompt_submit` (the module's `agent_state` source) both do this, each as one reducer. Their return enums (`StopOutcome`, `UserPromptOutcome`) exist so the caller can act on what the write actually did (e.g. recalculate the epic) without re-reading and re-deciding.

**A predicate over current columns cannot order two racing writes.** Serialising the writes does not order the *events*: which of two hooks reaches the board first is decided by the agent's session, not by us. `record_user_prompt_submit` voids the deferred `Stop` a human's prompt supersedes — but not one deferred by the turn that prompt itself started, whose write can land first. No boolean over the live columns separates those, and neither does a generation counter incremented by one hook and stamped by the other: the stamping hook reads the pre-increment value, so anything derived from write order inherits the race. What works is each hook recording its own **event** time — `tasks.stop_pending_at`, written by the defer branch — and the other comparing against it. Event times are fixed before either write is attempted, so the comparison is the same whichever commits first. Ties break toward the outcome that self-corrects. See `HookStop` / `HookUserPromptSubmit` in `docs/specs/agent-health.allium`.

Two consequences for tests. `stop_pending_at` is stored at millisecond resolution (millisecond-precision `stamp`, `src/sync/encode.rs`, not whole seconds) because the two events can share a second. And a test that needs one hook to be observably later than another must inject a `FixedClock` and advance it — two wall-clock reads in the same test can land in the same millisecond and tie.

## No reducer compares the caller with a host's owner

Dispatch assumes one database, one user and one machine (`docs/adr/0007-one-database-one-user-one-machine.md`), so a reducer that takes a host does not check who the caller is (`store-split.allium`, D11). Do not add an owner or `requested_by` comparison to a new reducer or to the board's request serving: a caller identity, a `requested_by` or an `owner` column is a stamp that is written and never compared.

Board code cannot name the module crate's constants: `dispatch-spacetime-module` is a dependency only under the `test-support` feature (`Cargo.toml`), so `cargo check --all-targets` builds such a use and the release build and verify's clippy do not. Give the board its own name (`crate::models::AnsweredBy`) and pin it to the module's in a test.

## Reparenting an epic — the store's guards, no immutability

`parent_epic_id` **is** mutable: `EpicPatch` declares it `nullable` (`src/models/patches.rs::EpicPatch`), `patch_epic` writes it (`src/store/queries/epics.rs::patch_epic`), `EpicService::update_epic` implements reparent-and-detach (`src/service/epics.rs::update_epic`), and the TUI has a reparent picker (`src/tui/ui/kanban/popups/reparent_epic.rs`). The guards are the store's, in the `patch_epic` reducer (`check_epic_patch` in the module crate), so every client gets them and a bare `patch_epic` call cannot skip them:

1. **Cycle detection** — the reducer walks the proposed parent's ancestor chain and refuses if the epic being moved appears in it (self-parent included). The refusal reaches callers as `ServiceError::Validation` with the store's wording.
2. **RepoGroup guard** — an auto-created `EpicOrigin::RepoGroup` sub-epic cannot be reparented *or* detached to root; either would orphan it outside its grouping root.
3. **The visited-set guard** in the store's epic-status recalculation — defence in depth against a row becoming its own parent.

The service keeps only the existence check on the proposed parent (a `NotFound` answer).

`UpdateEpicParams.parent_epic_id` is an `Option<Option<EpicId>>`: `None` leaves the parent alone, `Some(Some(id))` reparents, `Some(None)` detaches to root.

## Clippy lint rules

Custom lint rules are configured in `[lints.clippy]` in `Cargo.toml`. The pre-push hook enforces them via `cargo clippy --all-targets -- -D warnings` — note there is **no** `--fix`; the hook checks, it does not rewrite your source. When you discover a pattern worth enforcing, add a new entry with a structured comment explaining why. Consult the `/lint` skill for the full workflow.

**A clean incremental `cargo clippy` is not evidence a lint stopped firing.** Clippy does not re-emit warnings for crates it did not recompile, so after removing an `#[expect]` — or making any change whose whole point is that a lint no longer fires — an incremental run prints nothing whether or not the lint would still fire. Run `cargo clean -p dispatch-tui` first when the clean result *is* the thing you are asserting. (Editing the file usually recompiles the crate, but "usually" is not a verification strategy; the failure mode here is a confidently wrong conclusion, not an error.)

### Dropped errors: `disallowed-methods` on `Result`

`clippy.toml` bans `Result::ok`, `unwrap_or`, `unwrap_or_default`, `unwrap_or_else`, `map_or` and `map_or_else`: each turns an error into a value with no trace. Handle the error, or put `#[expect(clippy::disallowed_methods, reason = "...")]` on the statement that makes the call (a `let`, an expression statement, a tail expression, a match arm or a struct-literal field), saying where the error goes or why it carries nothing (a parser whose `None` is its answer, a saturating cast, a closure that logs). Do not write the same drop by hand (`.is_err()` on a probe, `.err().map(..)`, `Err(_) => None`) to step around the ban: match the error and say where it goes. `Option`'s methods are not covered. An environment read goes through `src/env.rs::env_var`, a regex literal through `src/patterns.rs::hardcoded_regex`, and a size cast for drawing through `src/text.rs::saturating_u16`, each holding the one expect. A lock goes through `src/unpoisoned.rs::Unpoisoned` (`lock_unpoisoned`, and `RwUnpoisoned` for an `RwLock`), not `lock().unwrap_or_else(PoisonError::into_inner)`. One `disallowed_methods` expect covers every banned method in its scope, a child wait as well as `.ok()`, so `scripts/check-statement-expects.sh` fails on one, or a `let_underscore_must_use` one, that sits on a `fn`, `impl`, `mod` or `trait`, or is an inner `#![expect]`, in non-test `src/`; give a second banned call inside an existing expect its own `#[expect]` with its reason. Test code is exempt as "Lint exemptions" below says. The `spacetime/module` crate is not linted by clippy in any gate, so the ban does not reach it yet.

### Lint exemptions

An exemption is `#[expect(lint, reason = "...")]` on the narrowest item or statement. `clippy::allow_attributes` turns an `#[allow]` into an error and `clippy::allow_attributes_without_reason` one with no reason, and an `#[expect]` whose lint stopped firing fails `-D warnings` as an unfulfilled expectation, so a stale exemption cannot stay. Clippy does not check an inner `#![allow]` that way, so write an inner exemption as `#![expect]` too. Two places keep an `#[allow]`: a macro body where only some expansions trip the lint (`src/mcp/handlers/args.rs::mcp_args`, with `#[expect(clippy::allow_attributes, reason = ...)]` beside it), and `dead_code` in the modules every integration test crate shares (`tests/common/mod.rs`, `tests/tmux_harness/mod.rs`), which some crates use whole and others in part.

Test code is exempt in one way at each level:

- `clippy.toml`'s `allow-unwrap-in-tests` and `allow-expect-in-tests` cover a `#[test]` function and anything in a `#[cfg(test)]` module.
- `src/lib.rs` carries `#![cfg_attr(test, expect(clippy::disallowed_methods, clippy::let_underscore_must_use, reason = ...))]` for the library's test code.
- Each `tests/*.rs` crate root carries one `#![expect(...)]` listing the lints that crate trips; a crate that trips none has none.
- `src/main.rs`'s test module trips none, so it has none; add the same `#[expect]` on `mod tests` when it does.

The `Cargo.toml` lints on dropped errors, `map_err_ignore` and the one on `Result::ok` results left unused, are exempt nowhere: no test code trips them. A helper gated by `cfg(any(test, feature = "test-support"))` is not test code to clippy in the non-test build, so it carries its own expect.

## Visibility convention

`App` fields use `pub(in crate::tui)` to restrict mutation to the TUI module. External code (runtime, MCP handlers) can only change `App` state by sending a `Message` through `app.update()`, which returns `Command`s. This keeps state transitions auditable in one place and prevents scattered mutation from outside the TUI boundary.

## Performance footguns

Two patterns have already caused bugs and must not be repeated:

- **`column_items_for_status` is test-only (compiler-enforced via `#[cfg(test)]`).** It calls `column_items_for_status_with_stats(status, None)`, which derives epic sort order by cloning subtasks on every invocation. In production render paths, always call `column_items_for_status_with_stats(status, Some(&stats))` with a pre-computed `EpicStatsMap` to avoid per-frame allocations.

- **No `std::fs` inside async handlers.** Blocking I/O on the async executor stalls the tokio thread pool. Any file-system operation inside an `async fn` must use `tokio::fs` or be wrapped in `tokio::task::spawn_blocking`.

  **Accepted exception:** `validate_repo_path` (`src/models/paths.rs`), called synchronously from `submit_repo_path` (`src/tui/update/forms.rs`). It does only a `.exists()`/`.is_dir()` stat — no file content is read or parsed — on the low-frequency repo-path form-submit path (once per new task typed), unlike the `~/.claude.json` read-plus-`serde_json`-parse that motivated moving the `Space`-key trust check off the render thread (`CheckTrustAndDispatch` in `src/tui/commands/task.rs`). Keep it inline; don't route it through a `Command` unless it grows beyond a bare stat.

## No domain entity is stored inline on the `Message`/`Command` bus

`Message` and `Command` are moved by value on every keystroke, every async
result and every loop iteration (`LoopEvent::Message`), so whatever the fattest
variant costs, every other variant pays. The rule: a variant that carries a
domain entity carries it boxed — `Box<Task>`, `Box<Epic>` — never inline. That
applies to the inner per-domain enums too (`TaskMessage`, `TaskCommand`,
`EditKind`), because the outer enums are only as small as what they wrap.

Do not rely on `clippy::large_enum_variant` alone to catch a regression here. It
compares the largest variant against the *second* largest, so it is blind to the
case these enums are most exposed to: several domains growing together, which
keeps the spread under the threshold while the total doubles. The
`assert_no_entity_inline` tests in `src/tui/types/tests.rs` assert the invariant
directly and run under `cargo test`.

An `#[expect(clippy::large_enum_variant)]` anywhere in this plumbing is a smell,
and its stated cause is not to be trusted: an unfulfilled expect fails the gate,
but one still fulfilled can outlive the reason it gives. Task #4231 removed
seven of them at once, when they were allows; only five were still doing anything.

## One bounded-child primitive: `run_bounded`

Every subprocess that must not be allowed to hang goes through `run_bounded` (`src/process.rs`) — `RealProcessRunner::run_with_timeout` is a one-line delegation to it, and so is the statusline decorator's chained command (`src/cli/statusline.rs`). Don't hand-roll a second spawn/deadline/`kill`/`wait` loop; extend that one instead.

A bounded child that can spawn children of its own (git over ssh or https) must run in its own process group, so a timeout kills them too: `src/process.rs::run_bounded` starts every child that way and kills the group at the deadline. A child killed alone leaves its helper running, holding the output pipes and the threads that drain them.

Once the child has exited, `run_bounded` still waits for stderr's EOF, because callers classify failures from stderr and a loaded host can schedule the drain thread late. It waits `EXITED_GROUP_STDERR_WAIT` (2 s) when the child's group is empty, and only `STDERR_GRACE` (100 ms) while a grandchild in the group may hold the pipe. Both stay short so a process holding stderr cannot stretch the call out to the deadline.

The own group has a second cost: a child in a background group that reads `/dev/tty` (an ssh passphrase, an https credential prompt) is stopped by SIGTTIN and hangs until the deadline. `run_bounded` therefore sets `GIT_TERMINAL_PROMPT=0` and keeps ssh in batch mode **without overriding the user's ssh config**: `GIT_SSH_COMMAND` outranks `core.sshCommand`, so it is set only when the caller already set it (with `-o BatchMode=yes` appended). Otherwise, for a `git` child, `run_bounded` reads the repo's `core.sshCommand` (one extra `git config --get`) and passes `-c core.sshCommand="<value> -o BatchMode=yes"`; unset means no ssh change. The feed runner (`src/feed/exec.rs::run_feed_command_bounded`) shares `process::non_interactive_env`; its `sh -c` command is not git, so it gets no `-c`. Git then fails with its real error instead of "timed out". A `git` child (bounded or not) also gets `LC_MESSAGES=C` without `LANGUAGE`, and an ambient `LC_ALL` is moved onto the other categories because it would outrank `LC_MESSAGES` (`src/process.rs::locale_env`), so the stderr matchers read English while hooks keep the operator's UTF-8 character type; feed commands do not.

**Which call sites must be bounded**, since "must not be allowed to hang" is the part that needs judgement: any subprocess that touches the network, and any that takes a git index or repository lock — a rebase, a merge, an abort, or the `status --porcelain` read beside them. The lock case is the one that gets missed: a human working in the same checkout while an agent wraps up is routine, not exotic. The git-writing path is fully bounded and has a test that says so — `finish_task_bounds_every_subprocess_it_runs` (`src/dispatch/finish.rs`) asserts that *every* call the path issues carries a timeout, so adding an unbounded one there fails the suite rather than shipping. One deliberately unbounded call remains: `teardown_task`'s `git worktree remove` (`src/git.rs::git_in_unbounded`), which a killed remove would leave half done. `clippy.toml` bans `ProcessRunner::run` and every std and tokio `Child` wait outside sites that carry an `#[expect]` with the reason, so a new unbounded call fails the gate.

A program that may hand off to a long-lived process of its own (`xdg-open` running the browser in the foreground) does not go through `run_bounded`, whose deadline would kill the operator's browser with it. It goes through `ProcessRunner::launch`: output discarded, waited for up to a bound, then left running and reaped on its own thread, never killed.

Note that `ProcessRunner::run_with_timeout` has a **delegating default** that ignores the timeout, so a new impl that forgets to override it silently un-bounds every one of those call sites with no compile error. Only `RealProcessRunner` and `MockProcessRunner` override it today.

`ProcessRunner::run_with_timeout_capped` is the same run keeping at most a given number of stdout bytes, for a caller that refuses output past a size anyway (the agent-diff pane's `DIFF_MAX_BYTES`, through `src/git.rs::run_git_capped`). Its default cuts the output after `run_with_timeout` returns; `RealProcessRunner` overrides it so `run_bounded`'s drain drops the excess as it reads, and the excess is never held in memory.

It is not boilerplate. It handles three OS hazards that a fresh implementation tends to get partly right: a child that never exits, output-pipe deadlock while we wait, and — for callers that pass a stdin payload — the bidirectional-pipe deadlock against a child that echoes as it reads once the payload passes the ~64 KiB pipe buffer. This repo has already had two independent implementations of it, differing in mechanics and in which hazards each covered.

Two properties are load-bearing and easy to break while "tidying" the wait. It waits on **stdout's EOF**, not on a poll timer, so a child that finishes early is noticed immediately — one of its callers is the statusline decorator, which runs on Claude Code's sub-second debounce, and a poll interval there is latency on every redraw. And the wait for *exit* that follows is bounded by the same deadline (paced by `EXIT_POLL_STEP`), because a child that closes stdout and keeps running would otherwise slip past the first bound into an unbounded wait. A child abandoned at the deadline yields an error and nothing else — output it had already produced is dropped with it, which for the statusline decorator is a spec guarantee (`ChainedCommandIsBounded` in `docs/specs/observability.allium`), not an implementation detail.

## One quoting layer per launch site

The agent launchers do not hardcode `claude` / `dispatch`: they read them from `ProcessRunner::agent_binaries()` (`src/process.rs`), which defaults to those bare names. That is the seam `tests/tmux_harness/mod.rs` uses to point them at stubs — never `PATH` manipulation. Interpolate via `claude_quoted()`, and keep every launch site at **one** quoting layer: `dispatch_with_prompt` passes the binary as bash's `$0` after its single-quoted script body precisely so it does not sit under two.

## `MockProcessRunner` vs a real tmux server

Two test styles cover tmux, and they prove different things. Picking the wrong one is not a style preference — it is how a broken command stays green.

- **`MockProcessRunner` proves *which command we sent*.** It records argv. Right for argv shape: flag ordering, target formatting, that an option is passed at all. The 100-plus inline tests in `src/tmux.rs` are this style and should stay.

- **A real tmux server proves *what tmux did with it*.** The only thing that catches wrong-pane, wrong-cwd, or wrong-pane-count bugs — because tmux resolves a loose target by **falling back**, not by failing. A `send-keys` with no `-t` inside `run-shell -bC` silently hits the session's active pane; a `%`-less pane target silently hits whatever index `pane-base-index` happens to make first. Both look like a well-formed command to a mock.

That gap is not hypothetical. #3781 was a `send-keys` target defect whose mock test pinned the broken string and passed. #3782 found three more of the same family (`pane_exists` blind, `pane_id_for_window` blind, swap by pane index). **If the assertion you want to write contains the words "which pane", "which cwd", or "how many panes", a mock cannot make it.**

Where to put a real-tmux test:

| Question | File |
|---|---|
| What topology and cwd does dispatch/resume/split actually build? | `tests/tmux_lifecycle.rs` — panes run the real shell with stub `claude`/`dispatch` binaries that record `argv`/`$PWD`/`$TMUX_PANE` |
| Which cwd does a split pane resolve, and did anything type into it? | `tests/tmux_split_hook.rs` — every pane runs a marked `cat >> log`, so both the directory and any synthesised keystroke are observable |
| Does a named target resolve to the window it names? | `tests/tmux_window_targets.rs` — colliding-prefix topology (`task-4` alongside `task-42`), so a prefix-matched target is observable as the wrong window being hit |
| Which pane does the agent-tree companion pane's diff open into, how wide is it, and which panes does the toggle kill? | `tests/tmux_diff_pane.rs` — an agent window with three panes, so "the window's single inactive pane" is observably not an identity |

All four share the rig in `tests/tmux_harness/mod.rs`: a private `-L` socket, `-f /dev/null` so the developer's `~/.tmux.conf` can't change the result, and drop-guard teardown. Start from `tmux_available_or_skip()` — it skips locally when tmux is missing but **hard-fails under `CI`**, so a missing tmux in the workflow can never quietly report green. Waiting on pane output goes through `poll_for` (the sole sanctioned `// allow-test-sleep`, see below), never a fixed sleep.

### A real-tmux test can still be insensitive to what it names

Reaching for the real server is necessary, not sufficient. Two shapes here pass against a deliberately broken implementation, and both bit during #3787:

- **Observing a pane's own log to detect a restart.** `respawn-pane -k` can kill the pane's first process before it writes anything, so a respawned pane's log is byte-identical to one that was never touched. A start-marker count "proving" no respawn happened passed against a hook whose guard had been deleted. Detect a restart from a value captured atomically at creation (`split-window -P -F '#{pane_pid}'`), or assert the *selection* rather than its consequence — evaluate the production format against the pane with `display-message -p`, keeping the format in one named constant (`tmux::SPLIT_NEEDS_CORRECTION`) so the test cannot restate it and drift.
- **Testing one mechanism while a second is live and repairs it.** The `after-split-window` hook corrects any pane that started outside the worktree, so an assertion that `split-window -c` placed a pane passes even with the `-c` deleted — the hook just puts it there a moment later. Quiesce the other mechanism (`set-hook -u after-split-window`) so the assertion can only pass for the reason it names.

The general rule: **mutate the fix and confirm the test fails.** A real-tmux test that never went red is evidence of nothing, and the failure modes above are invisible on inspection because both broken versions are green *and* behaviourally correct at runtime — the repair just comes from somewhere else.

### Writing a mock tmux test: `MockProcessRunner`'s window-lookup policy

Every `tmux::` helper that takes a window *name* first resolves it to a pane ID via `window_target` (`src/tmux.rs`) — an extra `list-panes` call, because tmux prefix-matches a bare `-t <name>`. `MockProcessRunner` therefore carries a `WindowLookup` policy (`src/process.rs::WindowLookup`) deciding how that lookup is answered, and the default is **not** "from the response queue":

| Policy | How the lookup is answered | When to use |
|---|---|---|
| `AnyName` (default, from `MockProcessRunner::new`) | Out of band: any name resolves, pane IDs `%0`, `%1`, … in first-seen order. **Not** taken from the positional response queue and **not** recorded in `recorded_calls()`. | The default. The subject is the operation, not the resolution. |
| `with_windows(&[…])` | Also out of band, but only the declared names resolve — anything else fails as absent. Pair with `pane_id_of(name)` to assert the resolved `-t %N`. | The topology matters — above all a prefix collision: `with_windows(&["task-42"])` then an operation on `task-4`, which must fail rather than hit `task-42`. |
| `with_queued_window_lookup()` | From the positional queue, and recorded like any other call. (`pane_id_of` panics — there is no fake server to ask.) | The lookup itself is the subject, or no call at all is expected (`MockProcessRunner::unused`). |

The consequence that trips people up: under the two out-of-band policies the lookup consumes no queue entry and appears in no `recorded_calls()` index, so `calls[N]` numbers the operation's own calls only — don't budget a listing response per helper invocation. Flip to `with_queued_window_lookup()` and the indices shift, because the lookup now occupies one.

A mock still can't verify that a target *resolved* correctly — it records argv, not tmux's reading of it. Exact-name resolution is covered by the `window_target` unit tests in `src/tmux.rs` plus `tests/tmux_window_targets.rs` against a real server.

### `MockProcessRunner` and the default-branch probe

An unqueued `git symbolic-ref` (the default-branch probe) panics by default, so a test cannot pass by quietly answering `main`. A fixture whose subject is not the base branch opts in with `with_no_default_branch()` (the probe answers "no default branch", out of band), or uses `MockProcessRunner::unused_but_branch_probe()` when it expects no other call. A test that should not depend on the probe at all passes `base_branch` explicitly. See `src/process.rs::MockProcessRunner`.

### Driving a dispatch: `DispatchScript`, never a hand-written queue

A dispatch is not one call, it is a sequence: `git symbolic-ref`? → `gh pr view`? → `git fetch` (×1 or ×`FETCH_MAX_ATTEMPTS`) → `git remote get-url` + `git ls-remote`? → `git rev-list`? → `git worktree add`? → `new-window` → `set-option` → `set-hook` → two `send-keys` → `split-window`.

Six of those steps are conditional, and the conditions interact:

- `fetch_origin` runs under `FetchPolicy::Required` for a fresh worktree and `BestEffort` for a reused one, so the retry budget is 3 or 1.
- `classify_fetch_failure`'s two probes land **between** attempt 1 and attempt 2, and only under `Required`.
- `select_start_point`'s `rev-list` runs only after a fetch succeeded, and only for `BaseRef::Branch` — never for a PR head.

So every index after the fetch depends on choices the test made earlier, which is precisely what ~45 sites each re-derived by hand.

**Never hand-write that queue.** Declare the shape with `DispatchScript` (`src/dispatch/mock_sequence.rs`) and let it derive both the responses and the indices:

```rust
let script = DispatchScript::dispatch();      // reused worktree, fetch ok, full launch
let mock = script.runner();
dispatch_agent(&task, "atlas", &mock, &mock, None).unwrap();

let calls = mock.recorded_calls();
let arg = find_call_arg(&calls, script.index_of(Step::SendKeysLiteral), "claude");
script.assert_matches(&calls);                 // the sequence is exactly what was declared
```

Three constructors name the families — `dispatch()`, `resume()` (tmux tail only), `provision()` (stops after the split hook) — and the modifiers name one axis each: `fresh_worktree()`, `no_fetch()`, `fetch_succeeds_on_attempt(n)`, `fetch_finds_no_origin_ref()`, `fetch_is_unreachable()`, `fetch_times_out(d)`, `local_ahead(n)`, `detecting_default_branch(b)`, `pr_head(PrHead::…)`, `fails_at(Step)`.

The fetch modifiers are not interchangeable, and the distinctions are load-bearing. `fetch_is_unreachable()` aborts a fresh dispatch but only warns on the reuse path; `fetch_finds_no_origin_ref()` is never retried, because retrying a branch that does not exist cannot succeed; `fetch_times_out(d)` queues a *success* that arrives too late, so it still fails if `provision_worktree` regresses to the unbounded `run` — a plain failure would not.

Two habits matter:

- Use `script.index_of(Step::X)` in place of a literal `calls[4]`. The index then comes from the same declaration as the responses, so the two cannot drift apart.
- Call `script.assert_matches(&calls)` wherever the sequence itself is load-bearing — that an aborted dispatch issues no tmux call, that a PR-head path issues no extra git query, that resume touches git not at all. It rejects an extra, missing, or reordered call, which a `vec![ok(), ok(), …]` with trailing comments cannot.

**Adding a subprocess call to `provision_worktree` or `dispatch_with_prompt`?** Add a `Step` and one line to `DispatchScript::steps()`. The self-tests in `mock_sequence.rs` drive a real dispatch and will fail until you do; every call site then follows for free. #3810 added one call the old way and had to hand-edit ~30 test functions, renumbering indices — and still left a stale entry behind.

Better still, keep the successful path free of new calls: probe only on the failure path, or read from disk instead of spawning. When a failure-path call is needed, add it to `DispatchScript` rather than queuing responses by hand. Where the exit code matters, call `git_checked` (or `run_git`); `git_in` returns the output whatever the exit.

`DispatchScript` assumes the `AnyName` window-lookup policy above (response index == recorded-call index). A test on `with_queued_window_lookup()` cannot use one.

**Adding a subprocess call to a shared tmux helper breaks queues in three ways.** One extra query inside a low-level helper once touched about 40 tests. Budget for all three. (1) A `DispatchScript` needs a new `Step`, even when its argv equals an existing step's, or `index_of` becomes ambiguous. (2) A hand-written positional queue needs a response spliced in *and* its hard-coded indices shifted; convert it to the script while you are there. (3) A `should_panic` test that swaps two calls to prove reordering is rejected stops reordering anything once both calls are the same command, and passes for the wrong reason; `assert_matches_rejects_a_reordered_call` in `src/dispatch/mock_sequence/tests.rs` swaps a different pair for that reason.

**A plain mock answers a window listing with no windows.** `MockProcessRunner::ok()` has empty stdout, so a teardown that first asks `list-windows` finds nothing and never issues `kill-window`. A gate or delay hooked on the kill then never engages, and the test passes by timing luck. Answer the listing with the expected window and owner, or gate the first tmux call as `src/runtime/tests/command_dispatch/retry_ordering.rs::GatedProbeTmux` does. Prove such a test by putting the old behaviour back and watching it fail.

**Adding a new *shape* (a new operation's sequence)? Sweep for the queues it obsoletes before you finish.** The value is not in the shape, it is in the hand-written vectors it replaces, and a repo-wide grep finds far more of them than the task description will name — #4216 was scoped at "four places" and found ~20, two of which were **already stale**: one omitted a preflight response so every later entry answered the wrong call, another led with a response the code never asks for. Both passed. That is the whole failure mode — a stale queue is silent, because most callers ignore stdout — so converting them is what turns the script from a nicety into the thing that would have caught them. Grep for `MockProcessRunner::new(vec![` and check every queue that drives the operation you just modelled.

#### The finish family

`finish_task` has the same problem one operation over: `git rev-parse --abbrev-ref HEAD` → `git status --porcelain` → `git remote get-url origin` → `git pull`? → `git rebase` → mid-rebase `git status --porcelain`? → `git rebase --abort`? → `git merge --ff-only`?. Four of the eight are conditional (and the three preflight reads each gate everything after them), which is why the dirty-worktree preflight landing was exactly the splice-a-response-into-every-vector episode the section above describes.

`DispatchScript::finish()` declares it. The default is the fullest successful path — a remote is configured, so the pull happens, and every call succeeds — and each modifier names one axis. `drive_finish()` runs a real `finish_task` against the paths and base branch the shape itself declares, and asserts the sequence:

```rust
let (calls, result) = DispatchScript::finish()
    .no_remote()
    .rebase_conflicts_in_stderr(&["foo.rs"])
    .drive_finish();                       // asserts the sequence for you
let err = result.unwrap_err();
```

Use `drive_finish()` rather than building the context by hand — it is what stops a test's `FinishContext` from contradicting the script it is driving. Reach for `runner()` + `finish_context()` only when you need the mock afterwards (to read `recorded_timeouts()`, say); `shared_runner()` is for the MCP tests, which feed the runner to `McpState` and never see the calls.

- **Preflight**: `base_branch(b)` (the branch HEAD is on and the rebase targets), `head_branch(b)` (HEAD is *elsewhere*, so the finish refuses at its first call), `current_branch_cannot_run()`, `dirty_primary(&["a.rs"])`.
- **Remote**: `no_remote()` skips the pull; `remote_probe_cannot_run()` does not — a probe that identified nothing is a failure worth naming, not a licence to rebase onto a base that was never refreshed.
- **Each fallible call** has three shapes: `*_fails()` (non-zero exit), `*_cannot_run()` (the runner itself returns `Err`, which `finish_task` reaches through a different arm and names differently), and `*_times_out(d)` (a *success* held back past the bound, so it still fails if the call ever regresses to the unbounded `run`) — for `pull_`, `rebase_` and `fast_forward_`.
- **Conflicts**: `rebase_conflicts_in_stdout(files)` / `..._in_stderr(files)`. Both streams are real axes, because `is_rebase_conflict` reads both and a regression to reading one would still pass the other's test. The files come back in the marker *and* in the mid-rebase porcelain read.

`assert_matches` checks one thing extra for a finish: each call's `-C` path, because a finish splits its calls across the repo root and the worktree and argv alone cannot tell its two `git status --porcelain` reads apart. A mid-rebase read issued against the repo root would name the wrong files in `RebaseConflict` and otherwise look like a perfectly correct sequence.

The guards run both ways: a finish shape rejects the dispatch modifiers, and a dispatch/resume/provision shape rejects the finish ones, with a panic rather than a silent no-op. (`fails_at` is the one exception in wording — a finish states its failures through the `*_fails`/`*_cannot_run` modifiers, and its panic says so.)

## No `tokio::time::sleep` in tests

Tests must never sleep on the wall clock to "wait for" background work or to cross a duration threshold, and must never **measure** it either. Both are flaky on slow CI (the work may not be done when the timer fires; the budget may be missed for reasons unrelated to the code under test) and needlessly slow the suite. `./scripts/check-no-test-sleep.sh` enforces this in the pre-push hook, rejecting in **test code**:

- `tokio::time::sleep(` — unconditionally: the `allow-test-sleep` marker below does not exempt it, because async test code always has a completion signal to await;
- `std::thread::sleep(` and `.elapsed()`.

Production timers are legitimate. The one production `tokio::time::sleep` is the frame-wait deadline in `next_loop_event` (`src/runtime/event_loop.rs`); the rule used to ban the call everywhere under `src/` on the premise that production never needs it, and that premise stopped holding when the event loop gained a deadline.

"Test code" means a test file — anything under `tests/`, under a `src/**/tests/` directory, or named `tests.rs` or `*_tests.rs` — **or** a **top-level** inline `#[cfg(test)] mod <name> { … }` block inside a production file. Inline modules used to be an entirely unchecked blind spot; the checker now tracks the top-level ones, opening a region at a column-0 `#[cfg(test)]` immediately followed by `mod <name> {` and closing it at the matching column-0 `}`. A `#[cfg(test)]` on anything else (a test-only struct such as `AlwaysFailRunner`) does not open a region. Production `tokio::time::sleep` (`next_loop_event`), production `std::thread::sleep` (`src/process.rs`, `src/runtime/mod.rs`) and production `.elapsed()` (every TTL and interval check in the TUI) are unaffected. The checker's own behaviour is pinned by `./scripts/test-check-no-test-sleep.sh`, also in the hook.

**The column-0 lean is a real remaining blind spot.** An *indented* `#[cfg(test)] mod` — most notably the macro-generated one inside `declare_id!` in `src/models/ids.rs` — is still invisible to the checker, and keeping wall-clock use out of those stays a review responsibility. The heuristic errs toward under-reporting rather than false positives, which is the right direction for a gate but means a green run is not proof.

The test-code check has one escape hatch, for the single shape a grep cannot tell apart from a fixed wall-clock dependence: a **poll loop** that checks a condition against a deadline, where only a genuine failure pays the deadline in full. Mark it with an `// allow-test-sleep: <why>` comment on the offending line or the line directly above (`poll_for` in `tests/tmux_harness/mod.rs` is the only current use — it polls for output delivered through a real tmux pane's tty, where no in-process signal exists, and carries the marker on both its sleep and its deadline check). The marker is not a way to keep a fixed sleep or a timing assertion: if deleting the surrounding condition check would leave the test passing, it is a fixed sleep and must go.

**Bounding a wait is not the same as asserting on one.** A test whose subject *is* a deadline (does `run_bounded` really kill a child that outlives its timeout?) still needs an outer bound, but it must come from the structure — `tokio::time::timeout` around the future, or `Receiver::recv_timeout` on a completion signal from a worker thread — not from an `assert!(start.elapsed() < …)`. Pick the bound so it sits well above the honoured path and well below the unhonoured one; `exec_feed_command_returns_err_when_it_exceeds_the_deadline` (`src/feed/exec.rs`) and `run_bounded_kills_a_child_that_closed_stdout_but_keeps_running` (`src/process/tests.rs`) are the two worked examples, both 50× above a 100 ms deadline and 6× below a 30 s sleep.

**And check the test isn't vacuous before converting it.** A stopwatch is sometimes the only thing propping up a test that was never testing anything, and converting it just launders the problem. Before reaching for a structural bound, ask what the assertion catches that the type system does not: a synchronous `fn` whose body is a bare `tokio::spawn` cannot await the work it spawns, so a "returns quickly" budget on one pins nothing and should be deleted rather than converted. The way to tell is a mutation — break the thing the test claims to pin, and if it still passes, delete it.

Use whichever of these fits the thing you're waiting on:

- **An event the production code already emits.** The feed runner sends `BoardEvent::EpicChanged` after each upsert, so feed tests await that instead of sleeping:

  ```rust
  let (mut runner, mut rx) = make_runner(db.clone());
  runner.tick().await;
  tokio::time::timeout(Duration::from_secs(5), rx.recv())
      .await
      .expect("timed out waiting for BoardEvent")
      .expect("channel closed");
  ```

  The `timeout` is a safety net (the test fails if the signal never arrives), not a timing assumption — the test proceeds the instant the event lands.

- **A test-only completion signal for detached writes.** When production spawns fire-and-forget work with no observable signal (the MCP handler's usage + trajectory writes), add an optional sender that the spawn fires on completion — `McpState::test_hooks.bg_write_done_tx` / `BackgroundWrite`, installed via `router_with_bg_done` / `test_state_with_bg_done`. It is always `None` in production. Mirrors the existing optional `notify_tx` pattern.

- **A FIFO for "did the grandchild die?".** `kill -0` cannot tell: it succeeds on a zombie. Make a FIFO with `mkfifo` in a temp dir, start the grandchild with its stdout redirected into it so that only the grandchild holds the write end, and read it to EOF on a thread that signals a channel; `recv_timeout` on that channel is the bound. `run_bounded_kills_the_childs_process_group_at_the_deadline` in `src/process/tests.rs` is the worked example.

- **An injected clock for time-dependent behaviour.** Hook-event timestamps persist at one-second resolution, so a test that needs two events in distinct seconds must not sleep ≥1s — inject `service::FixedClock` via `TaskService::with_clock` and `clock.advance(chrono::Duration::seconds(2))`. Production defaults to `SystemClock` (`Utc::now()`), so no call sites change.

- **An injected threshold when the behaviour under test is "did this take longer than X".** Don't sleep past the real threshold. Make the threshold a parameter the test can set to zero or to an hour, as the feed runner's interval and the subprocess deadline are.

## Tag system

Tags (`src/models/tasks.rs::TaskTag`): `Bug`, `Feature`, `Chore`, `PrReview`, `Research`, `Fix`, `Dependabot`, `ReleasePlease`. Most are **kanban labels only**.

Three mechanisms read the tag. Two of them select what a task becomes:

- `src/models/tasks.rs::DispatchMode::for_task` — `Research`, and only `Research`, and only when the task has no plan, routes to the dedicated research agent (`build_research_prompt`), whose prompt tells it to make no code changes. That is prompt wording only — research launches in auto mode like every other agent, with no `--permission-mode` flag. Everything else, plan or no plan, routes to `Dispatch`. There are only two `DispatchMode` variants.
- `src/models/tasks.rs::TaskTag::is_review` — true for `PrReview | Dependabot | ReleasePlease`. Inside the unified `src/dispatch/prompts.rs::build_prompt` this swaps in a review addendum from `src/dispatch/prompts/pr-review.md` or `dependabot.md` or `release-please.md`, skips the plan/implement instructions in favour of a trimmed trailing block, and — when the task carries a PR URL — bases the worktree on the PR's head branch instead of the repo's base branch, soft-falling back to the base branch if that can't be resolved (`src/dispatch/agents.rs::pr_head_branch`). It has a second, rendering-side caller: `src/models/columns.rs::ColumnSection::for_task` reads it as "this task reviews someone else's PR", which is what turns a `changes_requested`/`approved`/`review_rerequested` sub-status into the `changes requested by me`/`approved by me`/`re-requested from me` sections,. The module keeps its own copy of the tag list (`spacetime/module/src/session_request.rs::is_review_tag`), which `spacetime/module/src/pr_status.rs::apply_pr_status` reads to never mark a review task `commented`. A tag added to `is_review` that routes to the review agent but authors its own PR would mislabel both.

`Bug`, `Feature`, `Chore`, and `Fix` change nothing but the card badge.

The third reader is a **veto, not a selector**, and that distinction is the whole of it. A CVE-remediation task gets its own runbook in place of the design step, and what SELECTS it is the task's epic ancestry — the epic, or any ancestor, carrying `feed_role = cve` — never a tag. The tag only takes a task back out: `research`, `pr-review` and `dependabot` each claim it for their own path first. So the security feed scripts setting `fix` on every task they create makes `fix` look like the routing key when it is not one, and a hand-tagged `fix` on an ordinary task keeps its design step.

Two details worth knowing. The walk climbs to the root rather than reading one row, because `group_by_repo` lands feed tasks on a `repo-group` sub-epic whose own `feed_role` is `none`. And `research` is vetoed explicitly rather than left to the divert that usually handles it: `DispatchMode::for_task` routes any task with a plan to the standard path, research tag included, so a planned research task under the CVE root does reach the branch. See `CveRemediationSkipsTheDesignStep` in `docs/specs/dispatch-prompt.allium` for why board position won over three tag-shaped alternatives.

## No phantom symbol references in docs

`./scripts/check-doc-symbols.sh` (pre-push) rejects a backticked snake_case identifier that occurs **nowhere in the code**. It covers `AGENTS.md`, the topic files under `docs/`, `docs/specs/*.allium`, and the doc comments (`///`, `//!`) in `src/**/*.rs` — not plain `//` comments. Backticked lowercase module paths (`db::queries::f`) are checked too. It exists because `check-doc-paths.sh` validates paths but never symbol names, which is how two phantom function names survived until #3806 removed them by hand.

It is a **phantom check, not a definition check** — it asks "does this identifier occur in the code at all", not "is this a function". Matching against `fn <name>` definitions drowns in false positives (struct fields, enum variants, config keys, test helpers). The accepted tradeoff is a false negative: a renamed symbol whose old name still occurs somewhere in the code passes.

Two properties are load-bearing and easy to break:

- **The identifier index is built from code only, with comments stripped.** Index raw file text and every phantom self-validates through its own doc comment. `tests/` counts as code (the docs cite helpers like `poll_for`), and Allium spec bodies are a second index source because specs declare their own namespace — `repo_group` is an `EpicOrigin` variant and `current_tmux_window()` is spec-level pseudocode, both correct references that resolve only there.
- **Matching is whole-word.** No substring fallback, so shorthand for a longer real name (`install_plugin` for `install_plugin_in`) is a finding: name the real identifier. <!-- allow-phantom-symbol: install_plugin is the illustrative bad example in this very sentence -->

Escape hatch, for deliberate references to removed code and to external-crate names: an `allow-phantom-symbol: <why>` comment on the offending line or the line directly above, mirroring `allow-test-sleep:`. In a Rust doc block the marker is a plain `//` line interleaved between `///` lines.

Two surfaces are deliberately unguarded. `docs/plans/`, `docs/superpowers/`, and `docs/research/` are dated artifacts that describe code as it stood then. And **bare (un-backticked) identifiers in Allium `--` comments are not scanned** — doing so would catch #3806's `dispatch.allium` phantom, but measured 37 hits for 1 real finding. A checker that cries wolf gets bypassed, so that one stays uncaught by design; see `docs/plans/archive/2026-07-31-3807-check-doc-symbols.md`.

Bare PascalCase is unscannable for the same reason: an Allium block name and a Rust type name look identical, and the name alone says nothing about where it should live. Naming the owning spec fixes that, so **the possessive form `<spec>.allium's Block` IS checked**, against the spec it names — the same reasoning as `path.rs::symbol` below. Comments in the cited spec count, unlike in the code index: Allium introduces plenty of names in `--` prose rather than in a declaration (`tasks.allium`'s TaskTeardown, `agent-tree.allium`'s ToggleVsSplitPaneInteraction), and those are real names. #4539 added this after `agent-health.allium` was found citing `agent-tree.allium`'s AgentFileToolCompleted <!-- allow-phantom-symbol: naming the rot this paragraph describes; the trigger was deleted in e8cbc255 --> three months after that trigger was deleted.

### Quoted heading citations

`scripts/check-doc-headings.sh` is the third doc gate. It resolves **quoted** citations, which neither sibling could see: `check-doc-paths.sh` confirms a file exists without looking inside it, and `check-doc-symbols.sh` resolves identifiers, not quoted section names. Three shapes are checked, in `README.md`, `AGENTS.md`, `docs/*.md`, `docs/specs/*.allium`, `plugin/skills/*/SKILL.md`, and `src/**/*.rs` doc comments:

- `core.allium: "Interval literals"` — resolved against `docs/specs/core.allium`, whatever directory prefix the citation carries.
- `see "Column Sections" in docs/specs/core.allium` — the largest population in the corpus. A bare name resolves under `docs/specs/` for `.allium` and `docs/` for `.md`.
- a spec's own `see "Derived review sections" below` — **specs only**. In `AGENTS.md` the same shape points *out* of the file: "Your task is" above names the dispatch prompt, which is composed at runtime and is nowhere in the repo.

**Resolution is occurrence, not heading equality**, and it is case-insensitive. Requiring the quoted text to equal a heading was measured against the real corpus at #4760: it flagged 4 citations, of which 1 was real rot. The corpus legitimately cites a heading **prefix**, a heading **substring**, a **bolded list item** that is not a heading at all (`- **Bulk reads skip and warn.**`), and plain **prose** — four different shapes that would all have to be reworded to make a strict gate green. Requiring the text merely to *occur* in the target file flagged 2 across the same 67 citations, both real, none false.

What that gives up: a heading **demoted to prose within the same file** still resolves, because its text is still there. Renames and moves — the failure this gate exists for — leave no trace and are caught.

The first run found 6 (the strict-rule measurement predated the wrap handling below). All 6 were real: two citations named the wrong spec after #4738 moved sections out of `core.allium`, one of them a `src/` doc comment among the 32 that task repointed by hand; two pointed "above"/"below" at text that had been rewritten away; two named a section that now lives in a different file entirely.

Then it caught 3 more the same day, in the merge that brought `board-visuals.allium` onto `main`. That extraction moved a section out of `core.allium` and left two same-file `"…" below` citations pointing at a file the text had just left, plus one wrong-file citation that travelled along with the prose. That is the failure this gate exists for, reproduced by an unrelated task within hours of the gate landing — a section move is the normal way these citations rot, and hand-repointing is the normal way one gets missed.

**Citations wrap across comment lines, and un-wrapping is load-bearing.** 22 of the corpus's 75 citations span more than one line, and without a join each half reads as an unbalanced quote and the citation is invisible. The scan unit is a *block* — a maximal run of consecutive comment lines, joined with an offset map back to the physical line each character came from. A finding is reported at the line its match opens on, and a same-file citation excludes the full line span it occupies: excluding only the opening line let a wrapped citation resolve against its own tail and report success. A blank comment line ends a block, so a citation is never assembled across a paragraph break — joining across one would pair a quote ending paragraph A with an `above` opening paragraph B and invent a citation out of prose.

Escape hatch: an `allow-phantom-heading: <why>` comment on the offending line, on its wrapped continuation, or on the line directly above.

### `file:NN` vs `path::symbol` citations

A `file:NN` citation is only **bounds-checked**: `check-doc-paths.sh` confirms the file has at least that many lines, never that the line still holds what the doc says. Inserting lines into a cited file silently shifts every citation below the insertion point and the hook stays green — prefer the `path::symbol` form (`src/feed/exec.rs::exec_feed_command`), which at least cannot be shifted by an unrelated edit.

`path::symbol` is the **best-verified** citation form, and since #4097 it is checked strictly: `check-doc-symbols.sh` requires every `::` segment to occur in the cited file, so naming a real symbol that lives somewhere else is caught too. That is what closes the spec-first hole — #4091 specified `src/feed/cycle.rs::run_feed_cycle` <!-- allow-phantom-symbol: naming the rot this paragraph describes; the real symbol is FeedCycle::run --> and shipped as `FeedCycle::run` through two commits, green the whole way. The same pass now also checks `Type::method` citations (the deleted-`FeedJob` shape) and bare snake_case names of five or more words in specs and docs (the stale-test-name shape from #3989), backticked or not.

What is still not caught, and still needs a `grep` when you rename or delete something: a bare **PascalCase** type name with no `::` (indistinguishable from an Allium block name), a bare snake_case name of four words or fewer (below the noise floor — see the threshold note in the script), and any `file:NN` line number, which remains bounds-only. A `Type::method` check is also a *phantom* check, not a path check: it confirms both halves exist somewhere, not that the method hangs off that type.

The same hole has a **cross-file spec** variant, and it is the one that bites when a spec is split. `check-doc-symbols.sh` checks `` <spec>.allium's Block ``, but the far commoner idiom in this repo is the reverse — a backticked PascalCase name followed by `in`, then a backticked path under `docs/specs/` — and nothing checks that at all: the backticked `Name` is PascalCase, so the snake_case token pass drops it, and `check-doc-paths.sh` only confirms the file exists. Moving a guarantee to a new spec therefore leaves every such citation pointing at the old file with both gates green. #4760 is the gate script for it.

Until that lands, **grep the moved name across four surfaces, not one**: `src/`, `docs/specs/`, `docs/*.md` **and** `tests/`. #4759 moved six guarantees out of `dispatch.allium`, grepped the first two, and shipped two stale citations — in `docs/module-map.md` and `tests/feed_scripts.rs` — that only a review agent caught. `tests/` is the easiest to forget: `check-doc-symbols.sh` indexes it for symbols but does not scan it as a target.

The costliest uncaught shape is the **prose split**: a backticked symbol with its file in parentheses, `` `TmuxWindow::task_id` (src/models/tmux_window.rs) ``. Both halves pass independently — the path exists, the symbol resolves *somewhere* — but nothing ties them together, so moving the symbol leaves the citation stale with both checkers fully green. #4215 hit exactly this: the same rename left three `path::symbol` citations that the checker caught immediately, and two parenthesized-prose ones that survived a clean run of both gates and were only found by review. When you move a symbol, `grep` its bare name across `docs/` — a green hook is not evidence that prose citations followed it.

### Removing a feature sweeps the prose too

A grep of a feature's identifier spellings (snake_case, CamelCase, SCREAMING_CASE, string literals) finds every line the compiler cares about. It misses the doc comments, test comments, spec prose and `AGENTS.md` lines that name the feature in plain words, with spaces or hyphens, and no gate here checks those: the doc checkers read backticked symbols and paths only. Run a second sweep for the plain-English name. The survivors are usually lists ("the board, the main session, anything else") that still read as grammatical and are now wrong. Before you delete the removed member, ask what the list's other members are: the honest fix is often a sibling that was always there and went unmentioned. If the sweep finds a spec sentence citing a test the removal deleted, ask: either the property is now unreachable and the citation should say so, or coverage is being dropped and someone should choose that.

## Prompt and skill copy

These apply to the dispatch prompt (`src/dispatch/prompts/`) and the agent-facing skills (`plugin/skills/`).

### Name a skill and stop

When a prompt names a skill, it names it, says why, and stops. The behaviour comes from the skill once the agent loads it. A paraphrase in the prompt can only drift from the skill, and a step the prompt gives elsewhere (TDD has its own block) is not restated. `TheDesignStepNamesSkillsNotProcedure` in `docs/specs/dispatch-prompt.allium` holds this for the design step; it applies to every prompt addendum.

### Fix the skill text before adding machinery

When a dispatched agent misbehaves (it goes idle, skips a step, or asks when told not to), fix the skill copy first. Dispatch cannot make an agent act: runtime machinery here is a nudge with a guess about when to fire, and it competes with the instructions the agent already reads. Consider it only once the skill text is unambiguous and the agent still does not follow it. When the behaviour cannot be written as an instruction at all, for example when dispatch must observe something the agent has no way to report, ask the operator.

When an agent skips a step, tighten the step's own sentence in plain words, at the step where it applies, then re-test with a real run. A must-do checklist at the top of a skill, or a forced closing line that reports what ran, was tried and rejected as too scripty (task 99137).

### A skill is a goal and the few rules that matter

Write an agent-facing skill as its goal plus the few rules that matter, so the agent has room to judge; a numbered script with repeated warnings reads as noise. Skill tests pin some exact phrases and step headings, so when you trim a skill, keep those anchors or re-anchor the tests.

### Sample live data before trusting a parser in a prompt

A prompt step that parses, classifies or branches on the shape of external data can read well and still never match what arrives. Prose review cannot see that gap; only the data can. Before you reason about such a step, read real tasks from the epic that feeds it (`task_search`). The same holds for a step that names a command or a file layout. The dependency-bump runbook is the example: its title parsing expected Dependabot's form while the queue held Renovate PRs, and the classification is now code (`src/dispatch/bump.rs::classify`) specified against sampled PRs. When the data and the step disagree, find out which one is wrong (the feed's filter may have changed) before you rewrite either. The same goes for an API a skill encodes from another repo: a sibling checkout can be weeks behind, so `git fetch` and read the remote default branch, or a live GET against staging, before you write it down.

### Enforce a prompt's claim, then gate the sentence

When a prompt states a fact about how its task was created, enforce the fact where the data enters (the feed decode), and render the sentence only where the task's provenance shows the enforcement applied. Neither half is enough alone: enforcement does not stop an agent retagging a task over MCP, and gating alone leaves the claim unbacked. The review runbooks do both (`AReviewTaggedFeedItemNamesItsPr` in `docs/specs/feeds.allium`, `AReviewRunbookCarriesOnlyTheBranchThatApplies` in `docs/specs/dispatch-prompt.allium`). Watch for proxies: `Task.external_id` says that some feed created the task, not which one or with what filter. Ask before you add a `FeedItem` field to close the remaining case: that is a schema change.

### Renaming a workflow sweeps the hint bar

The kanban action-hint bar labels its keys with fixed words (`src/tui/ui/kanban/mod.rs`), and they tend to borrow the prompt's vocabulary. When you rename or retire a skill or phase the prompt names, grep `src/tui` for the old term as well as `src/dispatch`, `plugin/skills` and `docs/specs`, and expect hint-bar snapshots to change. Keep one user-facing verb per action: the label for starting a backlog task is "dispatch" whatever prompt it produces (`OneNameForStartingATask` in `docs/specs/dispatch.allium`).

### A repeat at a terminal branch is placement

Before you delete a prohibition that a runbook repeats, look at where the repeats sit. One restated at each terminal branch speaks at the moment an agent reaches for the forbidden action, which is not emphasis. State the prohibition once, beside its reason, and at each terminal branch state the end state that makes the action unnecessary ("the task is cleaned up when the PR merges"). Pin "stated once" with an occurrence count: presence assertions are what let the repeats pile up. A rule duplicated between a mode's addendum and the shared trailing block works the same way: emit it only on the paths whose addendum does not already say it.

### A rule a tool can refuse belongs in the tool

Prose that forbids a call reaches only the agents the prompt built, and only if they obey it. A tool that refuses reaches every caller, including a task dispatched by hand or resumed later. The review runbooks once opened with "do not wrap up"; `session_wrap-up` now refuses a review-tagged task (`ReviewTasksAreNotWrappedUp` in `docs/specs/mcp-task-tools.allium`) and the line is gone. A refusal must name the way out, and should show where the agent first looks (`task_search`), not only at the call, or the agent does work nothing wanted before it meets the refusal. A refusal is absolute: if there is a legitimate case for the action, give it an explicit escape hatch first, or ask.

A prompt line cannot forbid anything, so word it as guidance at the step where it applies. When you propose a fix for agent misbehaviour, ask first what the agent lacked (a tool, a path, a fact) and give it that; then the line has nothing left to forbid. This complements "Fix the skill text before adding machinery": clearer text fixes a step the agent misread, and a tool or a check fixes a rule that has to hold whatever the agent reads.

### Resolve a runbook's branches in the prompt builder

When a runbook has a conditional branch, choose it in the prompt builder and render only the steps that apply (`AReviewRunbookCarriesOnlyTheBranchThatApplies` in `docs/specs/dispatch-prompt.allium`; `cve_runbook` in `src/dispatch/prompts.rs` picks its merge steps from the feed's `fix-pr` label). Key the branch on a structured task field (a label, a tag, an epic), never on description wording a feed script writes.

### A tag that picks a runbook comes from a configured list

Derive such a tag from the deployment's list of what the runbook fits, not from a property that merely correlates with it. A login ending in `[bot]` says "a bot wrote this", not "this is a dependency bump": release bots end in `[bot]` too, and their PRs once got the dependency runbook, which can only hand them back as unclassified. `fetch-reviews.sh` now tags from `bots.conf` (`TagFromAuthorConfig` in `docs/specs/feed-scripts.allium`). Its one exception is deliberate: with `BOT_AUTHORS` empty, the `[bot]` suffix still earns the dependency tag, and the release tag never comes from the suffix. Where no such list exists yet, ask before you add a config knob beside one that already means the right thing.

### Gate prompt lines with an exhaustive match

When an enum's variants decide which lines a prompt emits, derive each condition with an exhaustive `match`, never `==`, `!=` or `matches!`. A comparison has an unwritten false arm, so a variant added later compiles, takes that arm on every line, and the only symptom is an agent that was never told something. This bug shipped twice. `src/dispatch/prompts.rs::Preceding::addendum_settles_tdd_and_allium` and its two siblings are the pattern. Name each condition after the reason the line is conditional, not after the states that happen to satisfy it, and where the condition is two independent reasons, write both. This earns its length where a wrong answer is silent; an enum whose misuse a test or the compiler catches loudly can use a comparison. If the match would change what an existing state emits, that is a behaviour change: spec first.

### Trimming a step keeps the cases it names

When you trim a skill step, do not replace an explicit instruction with "as the X skill describes". Agents follow the step's own words, and a case the step stops naming is dropped: the wrap-up rating step lost `not_applicable` this way, and full rating fell from 90% to 51% (learnings iteration run, 2026-11-18). "Name a skill and stop" is for a step whose whole behaviour comes from the skill; a step that lists cases keeps them. Before you trim a step, pin each case it must keep with a guarantee-text test in the skill's test module.

### Measure a guardrail before removing it

Before you propose removing a lifecycle guardrail or a skill step, measure what it has caught, not only what it costs. Session transcripts (`~/.claude/projects/*dispatch--worktrees*/*.jsonl`) and the MCP trajectory files show what the step did on past runs. Wrap-up's simplify step is the example: it cost time and usually changed nothing, but on large diffs its edits caught real bugs, so it is gated on changed lines (`SimplifyOnlyForLargeChanges` in `docs/specs/wrap-up-skill.allium`) rather than removed. For a guardrail with no history to mine, say that the case rests on reasoning, not data.

## Repeat audits read the last report first

Repeatable audits (codebase reviews, prompt and context-engineering audits, spec housekeeping) leave a dated report in `docs/plans/`. Read the previous one before proposing anything. A fresh pass re-derives findings an earlier one declined with reasons it had evidence for, such as where a repeated line sits in the control flow. Reading it also shows the reverse: a change an earlier audit made that later turned a premise false. `repo-health-review` does this for codebase reviews; every other repeat audit should too.

**The context-engineering pass is a drift audit.** Diff the agent-facing prose (`AGENTS.md`, `plugin/skills/`, the prompt builders and runbooks in `src/dispatch/`, the MCP tool descriptions) against the last pass (`git log --grep context-engineering`, or the task's predecessors) instead of re-reading all of it. Expect most regrowth in `AGENTS.md`. The prompt strings are pinned by `docs/specs/dispatch-prompt.allium` and snapshots, so a change there is spec-first. `task_update`'s description lists every field on purpose (`docs/specs/mcp-task-tools.allium`); do not trim it. Ask before removing a rule that reads as the operator's preference, even when it looks like over-constraint.

### Planning the Allium housekeeping review

The recurring Allium spec housekeeping review leaves its plan in `docs/plans/` (`*-allium-spec-housekeeping.md`). Merge sequential packages that edit the same spec into one task: each dispatched spec task pays a cold worktree, the full gates, `allium:weed` and a re-read, so a same-file pair costs double for nothing. Put every cross-spec trigger rename into one last package, because renames that touch emitters in many specs make most of the ordering edges. Cut packages that duplicate open backlog work. The operator cut a 30-task plan to 24 this way (2026-11-20). When a reviewer agent corrects an earlier checker fact, check the correction on a scratch copy before it goes into the plan: one such correction that round was wrong.

## Config a tool writes is JSON

A dispatch config file that an MCP tool or a TUI feature writes, rather than a person, is JSON with one self-contained entry per item, not TOML or YAML. `keybindings.json` is the example (`src/keybindings/overrides.rs`). The operator decided this for that file (task #99351): nobody edits it by hand, `serde_json` is already a dependency, it needs no comments, and one entry per item matches the MCP tool's argument and keeps one bad entry from breaking the rest. Do not argue for hand-editing comfort in such a file, and give its MCP write tool a TUI twin.

## Conventional commits

Commit subjects take the form `<type>[(scope)][!]: <description>`, with `<type>` one of `feat`, `fix`, `docs`, `chore`, `refactor`, `test`, `perf`, `ci`, `build`, `style`, `revert`. `!` (or a `BREAKING CHANGE:` footer) marks a breaking change. release-please reads the subjects on `main` to choose the next version and write the changelog, so a subject it cannot parse is a change it ignores.

`.githooks/commit-msg` runs `scripts/check-commit-msg.sh` on every commit once `core.hooksPath` is set (see "First-time setup" in `AGENTS.md`). Merge commits, `Revert "..."` and `fixup!`/`squash!`/`amend!` subjects pass unchecked. `scripts/test-check-commit-msg.sh` is the checker's self-test and runs in the pre-push hook and in CI. CI does not check the messages themselves: like every hook, `commit-msg` is local and `--no-verify` skips it. Commits made before the hook existed are not rewritten.

## `main` moves while you work

Other agents land on `main` during your session, so the snapshot you read at startup goes stale. Before wrapping up, run `git log
--oneline main..HEAD` **and** `git log --oneline HEAD..main` — the second is the
one that catches a base that moved under you. If it is non-empty, merge `main`
into your branch when you need its changes or to resolve a conflict. Do not re-run
the suite only because `main` moved: that costs a full run per agent per move,
and a later agent picks up and fixes any breakage the combination causes
(`AgentsRunTheVerifyCommand` in `docs/specs/mcp-task-tools.allium`). Assume a
function you did not write may have been rewritten since you read it.

**Rebase is this repo's wrap-up path.** Every task in the dispatch repo wraps
up by rebasing straight onto `main`; the operator decided this on 2026-11-25
(epic #69708, note #40). The repo's default wrap-up mode
(`dispatch repo set-wrap-up <path> rebase`, reference.md "Default Wrap-up
Mode") puts it on every new task, so the wrap-up skill asks nothing. A task
with no mode (one created before the default was set, or one whose mode was
cleared) still asks; an orchestrator asked that question for a task in this
repo answers "rebase" without passing it to the operator.

**On the rebase path, rebase rather than merge.** The wrap-up rebase is a plain
`git rebase <base>` (`src/dispatch/finish.rs`), which drops merge commits and
replays the commits under them. A conflict you resolved in a merge commit comes
back as a wrap-up conflict, and any fix you made inside the merge commit is
lost. When your branch is unpushed, run `git rebase main` yourself instead and
resolve each conflict on the commit that causes it.

**Do not hold a verified branch for a sibling to land first.** Two tasks that
touch the same files need no landing order: whichever lands second rebases and
resolves the overlap. Once your verify run is green, wrap up, and tell the
sibling what it will meet in your change (renamed items, code you removed).
Waiting on a sibling that has stalled leaves both tasks unlanded.

**Compare against `main`, not `origin/main`.** A sibling agent wrapping up with
the rebase path fast-forwards the *local* `main` in the parent checkout and does
not push, so `HEAD..origin/main` can be empty while `HEAD..main` holds the very
commit that moved your base. Fetching first does not help — there is nothing on
the remote to fetch. Substituting `origin/main` here reads as "main has not
moved" and is wrong in exactly the case this check exists for.

**A clean merge doesn't mean no conflict.** `HEAD..main` isn't only a code-conflict
check. A sibling task's commit can record a *design decision* — in a
`docs/plans/` doc or an Allium guarantee — that directly contradicts what you're
mid-implementing, in files yours never touches, so `git merge` succeeds with
nothing to resolve. Skim new commits' content, not just their file list, before
wrapping up; if one conflicts with a decision you're making this session, surface
it to the user rather than silently proceeding either way.

**Parallel rules-version bumps collide.** Two tasks that each change the module bump `RULES_VERSION` and `BOARD_RULES_VERSION` to the same next number. When you merge `main` and meet this, take `main`'s built module, renumber yours above `main`'s on both sides, add a history line for `main`'s number in `spacetime/module/src/rules.rs` if it lacks one, then rebuild the module and regenerate the bindings.

**Merge `main` before you hand out a wide test-file migration.** `main` splits large test files into directories, and an edit made to the old file is lost when the split arrives later. Bring the split in first: on an unpushed branch with `git rebase main`, as above.

**Re-run it before you describe current behaviour, not only before wrapping up.**
Answering a design question ("what happens today if…") from the snapshot you read
at startup states as fact something a sibling may have changed hours ago — and an
answer like that gets written into a spec, where it outlives the mistake. Check
`HEAD..main` first whenever the answer decides a design choice.
