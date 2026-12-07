# How-To Guides

## Adding a New MCP Tool

The registry is **generated**. `tool_definitions()`, the `tools/call` dispatch arm, and `TOOL_NAMES` all expand from the `mcp_tools!` macro's single declarative list (`src/mcp/handlers/dispatch.rs::mcp_tools`) — do not hand-edit any of the three, and read the macro's doc comment before adding an entry. How to word the description and arguments, and which access class to pick, is in [mcp-tool-design.md](mcp-tool-design.md).

1. **Add the argument struct** next to its siblings — task tools in `src/mcp/handlers/tasks/mod.rs`, other domains in their own handler module. Derive `Deserialize`, and annotate every integer field with a flexible deserializer from `src/mcp/handlers/types.rs`, since Claude Code may send integers as strings: `deserialize_flexible_id` / `deserialize_optional_flexible_id` / `deserialize_nullable_flexible_id` for entity ids (the field's type is the newtype itself — `TaskId`, `EpicId`, `LearningId` — never a bare `i64`), and the `*_flexible_i64` trio for genuine integers like `sort_order` or `limit`. Parse enum-valued fields into their model type at the boundary too (`status`, `tag`, `sub_status`, `url_type`) rather than carrying a `String` inward.

   Build errors, not JSON-RPC errors, are the goal here: an args struct's field types are the only thing standing between a mistyped handler and a `-32602` the caller only sees at run time.

2. **Define the handler** in the module matching the tool's domain (`src/mcp/handlers/tasks/crud.rs`, `tasks/dispatch.rs`, `tasks/wrap_up.rs`, `epics.rs`, `learnings.rs`, `managed_feeds.rs`). The signature is fixed by the macro:

   ```rust
   pub(crate) async fn handle_my_tool(
       state: &McpState,
       id: Option<Value>,
       _identity: &CallerIdentity,
       args: Value,
   ) -> JsonRpcResponse {
       let parsed: MyToolArgs = match parse_args(&id, args) { Ok(v) => v, Err(e) => return e };
       // …
   }
   ```

   Reads may go through `state.db`. **Mutations must not** — task and epic writes go through `state.task_svc` / `state.epic_svc` (`TaskServiceApi` / `EpicServiceApi`), because the service layer owns invariants like epic-status recalculation. `McpState.db` is typed `Arc<dyn store::TaskReadStore>` (`src/mcp/mod.rs::McpState`), so `state.db.patch_task(…)` is a **compile error**, locked in by a `compile_fail` doctest on `src/store/mod.rs::TaskReadStore`. <!-- allow-phantom-symbol: compile_fail is a rustdoc attribute, not our symbol --> Map service errors with `service_err_to_response`, and call `state.notify()` after a successful mutation so the TUI refreshes. See the [service mutation boundary](conventions.md#service-layer-is-the-mutation-boundary).

3. **Register the tool** by adding one entry to the `mcp_tools!` list in `src/mcp/handlers/dispatch.rs`: the `sync`/`async` kind, the access class (`read_only`, `write`, `idempotent` or `destructive`), the tool name, the handler path, the description string, and the JSON input schema.

   ```rust
   async write "my_tool" => tasks::handle_my_tool,
       "What the tool does, written for the agent that will read it.",
       {
           "type": "object",
           "properties": {
               "task_id": { "type": "integer", "description": "The task ID" }
           },
           "required": ["task_id"]
       };
   ```

   Use named error-code constants (`INVALID_PARAMS`, `INTERNAL_ERROR`, `INVALID_REQUEST`, `METHOD_NOT_FOUND`, `NOT_FOUND_CODE` — all in `src/mcp/handlers/types.rs`) in the handler rather than bare `-32602`/`-32603` literals. Where the failure is already a `ServiceError`, route it through `service_err_to_response` instead of hand-picking a code.

4. **Consider generating the boundary instead.** For a tool with a large, growing field set, declare it once with `mcp_args!` (`src/mcp/handlers/args.rs`) rather than hand-writing the struct, the schema and the mapping separately. One field list expands to the `Deserialize` struct, the tool's input schema (a `fn` you reference from `mcp_tools!` as `(tasks::update_task_schema())`), the arg→params mapping, and the `FIELD_NAMES`/`manual_fields()` introspection the parity tests derive from. `task_update` — fifteen fields — is the worked example; read the macro's module docs for the grammar and for when `[manual]` is the right mode.

   The macro only fits a tool whose service params type has chained setters, since every mode emits `params = params.setter(…)`. `UpdateTaskParams` qualifies; `UpdateEpicParams` and `CreateTaskParams` are built by struct literal, so converting those tools needs a service-layer builder or a new struct-literal mode first — a design step, not a rename.

5. **Write tests** in `src/mcp/handlers/tests/` (the file matching the tool's domain) using the helpers from `src/mcp/handlers/tests/mod.rs`. The canonical pattern:

   ```rust
   // For tools that only read state — use test_state():
   #[tokio::test]
   // allow-phantom-symbol: illustrative test name, not a real test
   async fn my_tool_returns_expected_data() {
       let state = test_state().await;
       let resp = call(&state, "tools/call",
           Some(json!({ "name": "my_tool", "arguments": { "id": 1 } }))).await;
       assert!(resp.error.is_none());
   }

   // For tools that trigger a fire-and-forget background write (e.g. usage
   // recording) — use test_state_with_bg_done() and await the signal
   // deterministically instead of sleeping:
   #[tokio::test]
   async fn my_tool_records_usage() {
       let (state, mut bg_done) = test_state_with_bg_done().await;
       call(&state, "tools/call",
           Some(json!({ "name": "my_tool", "arguments": {} }))).await;
       // Blocks until the spawned write completes — no tokio::time::sleep needed.
       bg_done.recv().await.expect("bg write signal lost");
   }
   ```

   Never use `tokio::time::sleep` in handler tests — the pre-push hook rejects it. See the "No `tokio::time::sleep` in tests" section of `docs/conventions.md` for the full rationale.

6. **Add the tool to the hand-listed registry tests.** These do not follow the `mcp_tools!` macro, and `cargo build` stays green when one is missed; only the full suite fails:
   - `every_tool_with_args_rejects_unknown_field` (`src/mcp/handlers/tests/mod.rs`) needs a line for the new tool in its `payloads` list, with valid ids.
   - `tool_definitions_carry_annotations` in the same file lists every `read_only` and every `destructive` tool. A tool of either class needs a line there.
   - A tool that reads only this machine's own files, never the shared store, goes in `STORE_FREE_TOOLS` (`src/mcp/handlers/dispatch.rs`). Every other tool is refused while the board's rows are not complete (`mcp-task-tools.allium: ToolsWaitForCompleteRows`). Mark a tool `read_only` in the tool table only when it writes nothing: `src/mcp/handlers/dispatch.rs::answer_tool` discards a read-only tool's answer when the rows stopped being complete during the call.
   - An update tool names its id argument after its noun, with `-` turned into `_` and `_id` appended: `epic-note_update` takes `epic_note_id`. `every_update_tool_description_names_every_field_it_accepts` derives the name that way to tell the selector from the fields, and requires every other argument to be named in the description. `task_update`, which selects with `task_ids`, is its one exception.

## Removing an MCP Tool

Reverse the steps above, but note that one test does **not** self-heal from the `mcp_tools!` macro like `tools_list_returns_tools` does: `every_tool_with_args_rejects_unknown_field` (`src/mcp/handlers/tests/mod.rs`) hand-lists every tool name in its `payloads` array. Deleting a tool's macro entry without also deleting its line there fails that test's `covered == all_tools` assertion at run time, not at compile time — `cargo build`/`cargo clippy` stay green.

1. Delete the `mcp_tools!` entry in `src/mcp/handlers/dispatch.rs` and the handler function/module.
2. Delete the tool's entry from `every_tool_with_args_rejects_unknown_field`'s `payloads` list.
3. Delete the tool's dedicated test file/module, and any doc references (`docs/module-map.md`, `CLAUDE.md`, relevant `docs/specs/*.allium`).
4. Run the full `cargo test` suite — grepping for the tool name is not enough to catch every reference; this hardcoded list is the proof.

## Adding a New TUI View/Mode

<!-- allow-phantom-symbol: `MyNewView` is the placeholder name for the variant you are adding -->
1. **Add a `ViewMode` variant** in `src/tui/types/state.rs` (e.g., `ViewMode::MyNewView { selection, saved_board }`).
2. **Add `Message` variants** for entering/exiting and any view-specific actions.
3. **Add `Command` variants** if the view triggers side effects (DB writes, shell commands).
4. **Handle input** in `src/tui/input.rs` — add key handlers under a new match arm for your `ViewMode`.
5. **Handle messages** in `src/tui/mod.rs` `update()` — process your new messages, return commands.
6. **Render** in the appropriate `src/tui/ui/` module — the board renderer is the `src/tui/ui/kanban/` directory (`mod.rs` holds `render()`, with `cards.rs`, `columns.rs`, `status_bar.rs`, and `popups/` beneath it); full-screen overlays live in `src/tui/ui/` (e.g. `input_form.rs`). Add a rendering branch for your view mode in `kanban::render()`.

## Adding a New Entity (with patch builder and sub-trait)

Adding a fully integrated entity involves five layers. Work through them in order:

1. **Domain model** (`src/models/`) — define the struct and any enums in the appropriate domain file. For nullable fields that agents or the TUI can set/clear, plan to use `FieldUpdate` (service layer) and `Option<Option<T>>` double-Option (DB layer); see the [FieldUpdate](conventions.md#fieldupdate--nullable-string-fields) and [TaskPatch/EpicPatch](conventions.md#taskpatch--epicpatch--double-option-in-the-db-layer) conventions.

2. **Store table and reducers** (`spacetime/module/src/`) — add the table and a reducer per write, mirror them in the in-memory store (`src/sync/memory_caller/`, which `Store::open_in_memory` runs), then rebuild with `./scripts/build-managed-module.sh` and regenerate the client bindings with `./scripts/regenerate-spacetime-bindings.sh`. SpacetimeDB automigrates a new table or an appended column; it cannot drop a table that holds rows. See [docs/testing.md](testing.md) ("SpacetimeDB module and CI details").

   A root `cargo build` compiles neither the module crate's own tests nor most of the suite, so these steps fail only under the verify command. Do them up front:
   - **A table that snapshots carry** (`SharedTable::ALL` in `src/spacetime/snapshot.rs`) needs its own `seed_<table>` reducer in `spacetime/module/src/seed.rs`; regenerate the bindings after adding it. It also needs an arm in `burn_id_sequence` (`spacetime/module/src/sequence.rs`), even when it generates no ids: those tables share the arm that does nothing. Only the live-store test `every_shared_table_is_a_table_the_burn_accepts` (`tests/spacetime_module/sequence.rs`) catches a missing arm. The snapshot schema test needs the table listed or excluded.
   - **A table served through a per-caller view** needs the view's read in `StoreReads` (`spacetime/module/src/views.rs`) and a stub for it in the module crate's own unit-test implementation (`spacetime/module/src/tests/views.rs`), a case in `src/sync/tests/view_updates.rs` (an update arrives as an insert then a delete, see "Read enforcement: per-caller views" in [architecture.md](architecture.md)), and an entry in `subscription_queries` (`src/sync/sdk_connector/queries.rs`) and its test.
   - **The board side**: the SDK row wiring, the rows store's upsert, remove and retire, and all three `ReducerCaller` implementations, the recording test caller included.
   - **The rules version.** `RULES_VERSION` and `BOARD_RULES_VERSION` move together (CLAUDE.md, "Store Layering"). Check the doc comment on `RULES_VERSION` (`spacetime/module/src/rules.rs`) for whether your change warrants a bump: its history shows bumps for a reducer or procedure the board now calls, which an old module lacks.
   - **A module procedure cannot share a name with a table accessor**: the wasm build fails with a duplicate describer symbol.
   - **Format, then build.** Run `cargo fmt` at the repo root before `./scripts/build-managed-module.sh`, and rebuild the module and the bindings after the last module edit. Formatting after the build can change module files and stale the wasm's source hash.

3. **DB trait and queries** (`src/store/mod.rs`, `src/store/queries/`):
   - Define a narrow sub-trait (e.g., `trait NewEntityCrud`) with CRUD methods. Follow the [trait-narrowing convention](conventions.md#db-trait-narrowing--take-the-narrowest-sub-trait-you-need).
   - Add `NewEntityCrud` to `TaskStore`'s member list, and give every read and write a store path: a table in the SpacetimeDB module, reducers for the writes (a `ReducerCaller` method), the rows in `SharedRows`, and the `Store` impl in `src/store/queries/` — reads query `self.rows`, writes encode a row and call `self.caller`. See "The store seam" in [conventions.md](conventions.md#the-store-seam--retired-and-where-reads-and-writes-go-instead): there is no local fallback, so a read whose rows are not subscribed has nothing to answer from.
   - Add `NewEntityCrud` as a supertrait of the store the holders actually carry. `McpState` and `TuiRuntime` hold `Arc<dyn TaskReadStore>` (`src/mcp/mod.rs::McpState`), so a **read** trait belongs on `TaskReadStore`; a **mutating** trait belongs on `TaskStore` and stays out of `TaskReadStore` — that split is what makes bypassing the service layer a compile error.
   - Implement `impl NewEntityCrud for Store` under `src/store/queries/` (a new file per domain, wired into `src/store/queries/mod.rs`). Each method hands the call to the attached port; there is no local connection.
   - Define a `NewEntityPatch` builder struct with `Option<Option<T>>` for nullable fields; carry it through the port's reducer call.
   - Write a corresponding `NewEntityFilter` if list queries need filtering.

4. **Service layer** (`src/service/<entity>.rs`) — create `NewEntityService` holding `Arc<dyn NewEntityCrud>`. Add `create_`, `get_`, `list_`, `update_`, and any lifecycle methods. Use `ServiceError::Validation` for input errors, `ServiceError::NotFound` for missing rows, and `anyhow` for DB I/O errors. Accept `FieldUpdate` for nullable string fields, map to `Option<Option<T>>` before writing the patch. Declare the new module in `src/service/mod.rs` and add `pub use` re-exports so callers are unaffected.

5. **MCP handler** (if agents need to interact) — follow [Adding a New MCP Tool](#adding-a-new-mcp-tool). For read-only tools, hold the narrowest sub-trait; for mutating tools, route the write through the service layer (never `state.db`) and call `state.notify()` afterwards.

6. **Tests**:
   - DB-layer tests in `src/store/tests/` (the file matching the entity's domain) using `Store::open_in_memory()` (the in-memory store).
   - Service-layer tests inline in the corresponding `src/service/<entity>.rs` file.
   - MCP handler tests in `src/mcp/handlers/tests/` (the file matching the tool's domain) for any new tools.

7. **Spec** (`docs/specs/`) — write or extend an Allium spec to document the entity's lifecycle, rules, and invariants. Use the `allium:tend` skill and run `allium check` to validate syntax.

## Adding a Plain Task or Epic Column

A column that only stores a value, with no new behaviour, is a mechanical change of about twenty files. Do not refactor on the way: an older column commit touched about sixty files because it also changed behaviour.

1. Append the column **last** in the module's `Task` (or `Epic`) table (an appended column with a default automigrates), give it a value in `blank_task` (or `blank_epic`), and add it to the patch struct and its all-fields patch test.
2. Rebuild the module and regenerate the bindings (step 2 of [Adding a New Entity](#adding-a-new-entity-with-patch-builder-and-sub-trait) has the commands and the format-first order).
3. Follow the compiler: the sync encode and decode, both mirror lists in the in-memory caller (`src/sync/memory_caller/`), the `patch_struct!` field and the domain `Task` with its `Default`.
4. Then the lists the compiler cannot see: the snapshot column lists (the sentinel list and the module-only list), and the JSON fixtures in the live-store and conformance tests, which fail with `missing field` until updated.

A rule the module enforces on writes to the column is not plain. It goes in a pure function in the module crate that the in-memory caller also calls, so the two cannot drift; check `RULES_VERSION` for a bump.

## Stacking Dependent Tasks

A stack is a chain of tasks whose `base_branch` is the branch of the task below, so each opens a PR on top of the last.

**Predicting a branch name.** A task's branch does not exist until it is dispatched, so the next task's `base_branch` has to be predicted. The branch is the worktree name, `<id>-<slug>`, built by `src/dispatch/worktree.rs::worktree_paths`. The slug comes from `slugify` (`src/models/tasks.rs`): the title lowercased, each run of other characters turned into one `-`, cut to 50 characters with no trailing dash. The id is known once the task is created. A title edited before dispatch changes the branch. Write the dependency and the predicted name in each stacked task's description, and check it against the real branch (`git branch` in the repo) before dispatching the next task.

**A rebase pass over a live stack.** When each branch has its own running agent, the tips move while you read them:

1. Message each branch's agent with the tip you have, and ask it to correct the tip and confirm it is done. A tip read a minute earlier is often one push stale, and a stale SHA makes `--force-with-lease` fail or skips a commit.
2. Fetch again right before you start.
3. Check each replay two ways: the file set is byte-identical to before, and the affected module compiles. When a lower PR changes a shared type, a signature drift fails to compile instead of conflicting, which a file-set check cannot see. Where the behaviour is in test assertions, ask the branch's agent to run that module's tests after the pass.
4. Hand a conflict back to the branch's agent instead of resolving it yourself. A mechanical resolution can bring back prose or logic a later commit replaced on purpose.

## Knowledge Base MCP Tools

Five MCP tools manage the knowledge base from within an agent session:

- **`learning_record`** — record a new entry in the knowledge base (immediately active in future dispatch prompts)
- **`learning_search`** — retrieve approved entries relevant to the current task's context; supports `tag_filter` and `limit`. With `list=true` it is the curators' read of unsorted entries: one epic's curation set oldest first (`epic_id`), or without it the gardener's batch (entries with no epic, then the rest; none an open epic with an orchestrator still holds). An epic's orchestrator passes its own name as `task_id`
- **`learning_sort`** — mark entries a curator sorted and left in the store, so the next run skips them
- **`learning_rate`** — give feedback on a retrieved entry: `helped` increments `upvote_count`; `wrong` decrements it (a downvote; may go negative) without changing status
- **`learning_delete`** — permanently delete a knowledge base entry by ID; returns an error if the ID does not exist

**When to call these tools:**
- Call `learning_search` at the right moment — not just at task start.
- Call `learning_record` when you discover a pattern worth capturing for future agents (pitfall, convention, landscape, etc.).
- Call `learning_rate` when you act on a retrieved entry — `helped` if it applied, `wrong` if it misled you. Rate an injected entry that did not fit the task `not_applicable` (score unchanged; three from one repo with no `helped` keep the entry out of that repo's dispatch prompts). Only entries surfaced to you this task (injected or returned by `learning_search`) can be rated.

**Scope auto-derivation:** omit `scope_ref` — the MCP handler derives it from the task's repo or epic automatically. Pass `scope_ref` explicitly only to override.

**Scopes at retrieval time**: a `learning_search` call for a task returns the union of all approved learnings where:
- `scope = user` (always included)
- `scope = repo` and `scope_ref` matches the task's repo path
- `scope = epic` and `scope_ref` matches the task's epic (only if the task belongs to an epic)

See `docs/reference.md` → *Learning Store* for the full scoping model with examples.
