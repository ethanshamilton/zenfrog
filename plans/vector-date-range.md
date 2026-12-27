# Date-Filtered Vector Retrieval Plan

## Context

Semantic retrieval cannot currently constrain results to a time period, so questions such as “What was I anxious about last summer?” either search by meaning without respecting the period or require a separate non-semantic date query. BAML also has no explicit current date, making relative phrases ambiguous during retrieval and synthesis.

The intended outcome is one vector call that can optionally apply an inclusive date range inside LanceDB, with all retrieval/response prompts grounded by one machine-local `current_date` computed per request. Existing direct-search and frontend contracts remain unchanged.

## Approach

- Add a typed optional date-range object to `VectorSearchCall`; keep its two boundaries coupled rather than introducing independently nullable fields.
- Instruct planning/review prompts to resolve relative periods against `current_date` and emit explicit `YYYY-MM-DD` boundaries. Keep `DATE_RANGE_SEARCH` for exhaustive chronological retrieval; filtered vector search remains relevance-ranked and limited.
- Represent the optional range in Rust as `Option<(String, String)>`, validate non-empty ordered boundaries, and include it in call fingerprints and trace text.
- Extend `Db::get_similar_entries` with an optional range and apply the existing escaped `date >= ... AND date <= ...` predicate directly to the LanceDB vector query. The journal `date` column is already ISO-formatted UTF-8, so no schema migration or Rust-side post-filtering is needed.
- Compute `chrono::Local::now().date_naive()` once in each chat request path and pass that same value to every BAML function involved in retrieval or response: `IntentClassifier`, `AgentPlanner`, `AgentReviewer`, `DirectChat`, and `AgentSynthesizer`. Personality classification and thread-title generation remain unchanged because they do not interpret time or answer the user.
- Use the desktop machine’s local date. Do not add timezone/date fields to `ChatRequest`; that is only needed if execution moves off the user’s machine.

## Files to modify

- `src-tauri/baml_src/completions.baml` — add the optional vector date range, `current_date` function arguments, and temporal-grounding instructions.
- `src-tauri/baml_src/agent_evals.baml` — supply fixed dates to existing evals and add a relative-period vector retrieval case.
- `src-tauri/src/agent_runtime.rs` — carry, validate, fingerprint, and trace vector date ranges.
- `src-tauri/src/db/lance.rs` — add the optional native vector-query predicate and a focused filtered-vector test.
- `src-tauri/src/llm.rs` — compute/reuse the request date, pass it to BAML, and forward vector ranges to the database.
- `src-tauri/src/lib.rs` — pass `None` from the existing unfiltered Tauri vector-search command after the database signature changes.
- Generated `src-tauri/src/baml_client/**` — regenerate with the pinned BAML CLI.

## Reuse

- `Db::get_similar_entries()` and `escape_sql()` in `src-tauri/src/db/lance.rs` for native LanceDB filtering.
- The predicate semantics already used by `Db::get_entries_by_date_range()` in `src-tauri/src/db/lance.rs`.
- `ToolCall::validate_batch()`, `fingerprint()`, and `trace_query()` in `src-tauri/src/agent_runtime.rs` for mechanical enforcement and backward-compatible tracing.
- The per-request `BamlAsyncClient` flow in `src-tauri/src/llm.rs`; only one local date string is added alongside it.
- Existing ingestion/database fixtures and BAML eval structure rather than adding new test infrastructure.

## Steps

- [x] Add a `SearchDateRange { start_date, end_date }` BAML class and optional `date_range` field to `VectorSearchCall`.
- [x] Add `current_date` to retrieval/response BAML functions and prompt instructions for resolving relative periods into inclusive ISO date ranges without overstating recency.
- [x] Update all BAML eval arguments with deterministic dates and add a time-bounded semantic retrieval eval.
- [x] Extend the Rust vector tool variant and generated-type conversion with `Option<(String, String)>`; validate boundaries and include them in fingerprints and legacy trace text.
- [x] Apply the optional escaped date predicate directly to the LanceDB vector query, while preserving unfiltered behavior for callers that pass `None`.
- [x] Compute one machine-local date per direct-chat or agent-chat request and reuse it across all applicable BAML calls; forward planned vector ranges to LanceDB.
- [x] Regenerate the BAML Rust client and update the existing unfiltered Tauri caller.
- [x] Add focused runtime and database checks for valid/invalid ranges, distinct fingerprints, inclusive filtering, and unchanged unfiltered retrieval.

## Verification

- Run `baml-cli --features beta check`, list the BAML evals, and regenerate with the pinned CLI version.
- Run `cargo fmt`, `cargo check`, and `cargo test` under `src-tauri/`.
- Run `npm run build` to confirm the unchanged frontend/Tauri contract still compiles.
- Manually verify an agent question with a relative period produces one vector call containing resolved dates, excludes a closer out-of-range entry, and synthesizes the answer relative to the injected current date.
- Confirm an unbounded semantic question still performs the same unfiltered vector retrieval and that `DATE_RANGE_SEARCH` remains available for exhaustive period queries.
