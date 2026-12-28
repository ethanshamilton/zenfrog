# Zenfrog: journal access for AI agents

## Context
Zenfrog ties journal access to the desktop agent. Make the same journal available to other agents without requiring a running UI, changing original entries, or replacing the current chat. Custom evals are out of scope.

## Approach
Start with a shared Rust journal library and one local executable supporting stdio MCP and CLI commands. Keep Tauri and BAML in the desktop app. Open an explicitly selected existing index for agent reads; never trigger startup ingestion or silently create an empty database. Desktop debug and release paths differ today.

## Files to modify and reuse
- `src-tauri/Cargo.toml`, `src-tauri/src/lib.rs`: separate Tauri path resolution and `DbState` from shared configuration.
- `src-tauri/src/db/{mod,lance,ingest}.rs`, `src-tauri/src/models.rs`: reuse `Db`, `DbConfig`, entry/date/vector queries, log and taxonomy reads.
- `src-tauri/src/{ai.rs,ingestion/mod.rs}`: keep network calls and ingestion separate from opening an index.
- New `src-tauri/crates/journal-core/` and `src-tauri/crates/zenfrog-cli/`: move shared modules rather than copying them; keep protocol code in the executable.
- `src-tauri/src/{llm,agent_runtime}.rs`, `src-tauri/baml_src/completions.baml`: reuse `AgentState`, `EvidenceStore`, `ranked_round_robin`, budgets and traces.
- `src-tauri/src/db/lance.rs`: preserve `compact_message_metadata` and resolve saved citations by ID rather than storing full entries in chat.
- `src/{types.tsx,services/api.ts}`, `src/components/{ChatInterface,DocumentViewer}.tsx`, `src/pages/SettingsPage.tsx`: extend existing metadata, document viewer and settings.
- `README.md`, `.env.example`: document setup, permissions, backups and data flows.

## Steps
Ship each phase independently. Keep standalone chat working throughout. No external agent may edit original journal entries.

### 1. Read-only journal access
- [x] Make `src-tauri` a Cargo workspace. Extract storage, shared models and supporting ingestion code without coupling the headless executable to Tauri or BAML. Preserve desktop commands and on-disk formats.
- [x] Add `open_existing` distinct from `Db::connect` (creates directories) and `startup_ingest` (writes tables and may contact providers). Require an explicit absolute index path from trusted launch configuration. Fail clearly on missing or incompatible data. Show the desktop index path in Settings.
- [x] Enforce directory and private-tag exclusions before returning results, counts, tags or ID lookups. Use opaque IDs rather than existing path-bearing daily IDs. No arbitrary file reads. Keep chat history and remote embeddings off by default. Explain that an external client can forward returned text to its model.
- [x] Expose `journal_stats`, `list_entries`, `read_entry`, keyword `search`, `search_logs`, `list_tags` and `get_tag` through one shared query implementation. Use bounded previews, explicit full reads, JSON CLI output and an MCP stdio adapter using the Rust MCP SDK. Reserve stdout for protocol output. Document launching from Pi.

### 2. Search across time
- [x] Compose date, type, tag and text filters. Add semantic and hybrid search using existing vector queries and rank fusion, surrounding entries, and opt-in chat search. Apply permissions before ranking. Let keyword search work without an API key.
- [x] Replace newest-first truncation for chronological investigations with stable date + ID pagination. Return matching and examined counts, gaps and truncation. Distinguish daily dates from evergreen file modification times.
- [x] Add deterministic grouped counts, comparisons between periods and evenly distributed time samples. Label samples as such. Correct the BAML claim that a capped date query is exhaustive.

### 3. Verifiable desktop answers
- [x] Load bounded relevant history before planning and review, not only synthesis. Build the synthesis prompt and visible-source metadata in one pass. Excerpt oversized entries instead of dropping all subsequent evidence.
- [x] Ask for source IDs, validate them against what was sent, and link supported citations to the original passage in `DocumentViewer`. Separate retrieved, sent and cited sources; show failures, missing material and coverage. Handle legacy messages and changed or deleted sources without silently substituting text.

### 4. Optional agent contributions
- [ ] Store AI notes as Markdown under a dedicated root outside original journal ingestion. Record provenance, dates, supporting and contrary references, and review status. Keep inference distinct from journal text; only the user may endorse, dispute or retire a note.
- [ ] Enable note creation/revision and `create_log_event` separately by explicit opt-in, with user approval in the desktop app before persistence. Keep desktop as the sole writer. Reject path escapes and stale revisions. Leave original-entry writes unavailable.

### 5. Simplify standalone chat
- [ ] Use the same journal tools for desktop retrieval. Try a bounded model/tool loop alongside the current planner/reviewer. Retain permissions, trace events, cancellation, time and call limits, personality instructions and saved threads. Keep the existing path until manual checks show parity across supported providers; remove redundant orchestration only then.

### 6. Resilient indexing and privacy
- [ ] Open the last good index immediately and run refresh in the background with progress, retry and failure reporting. Keep text searchable without vectors. Track content hash and embedding model/version for both daily and evergreen documents; rebuild stale vectors and add passage retrieval for long entries.
- [ ] Offer local embeddings and an offline setting that blocks all provider calls, including transcription, titles and chat. Show which providers receive which data before enabling network features. Never mix incompatible vector spaces.
- [ ] Before changing storage, export and verify restore of logs, threads/messages, taxonomy and AI notes. Rebuild derived indexes side by side from Markdown, validate counts, then switch over. Preserve the previous index for rollback.

## Verification
- [ ] Run `cargo test --workspace --manifest-path src-tauri/Cargo.toml` and `npm run build`. Use disposable Markdown, logs and a temporary LanceDB throughout. No custom model evals.
- [ ] With desktop closed, connect via Pi and compare CLI/MCP results with desktop reads. Check missing paths create nothing, no provider keys are needed, excluded records cannot be inferred from counts or fetched by ID, and read-only access leaves sources unchanged.
- [ ] Page through more than ten entries including tied dates. Check no duplicates or omissions, exact counts and representative sampling. Ask a follow-up, open a citation, reload the thread and verify the same passage or an explicit stale-source warning.
- [ ] Deny and approve note/log proposals; verify only approved changes persist. Simulate an interrupted reindex and an offline restart, verify keyword search, then restore an export into a clean directory and compare records.
