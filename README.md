# Zenfrog

## Agent access and privacy

The read-only agent interface uses the existing local index. It does not read source files, run ingestion, send embedding requests or include chats by default. `#private` and its descendants are excluded case-insensitively. Additional excluded tags and absolute directory prefixes are set at launch, never by tool arguments. Directory rules match **indexed paths**, not filesystem aliases; exclude every indexed spelling. They do not redact references in other records. IDs hide paths but are not access tokens.

An external client can forward everything it receives to its model. Only connect trusted clients. These controls apply to the journal tools, not to other filesystem or shell tools available to an agent.

## CLI and Pi

Build from the repo root. Copy the absolute index path from desktop Settings after indexing. The CLI doesn't load `.env`.

```sh
cargo build --manifest-path src-tauri/Cargo.toml -p zenfrog-cli
bin="$PWD/src-tauri/target/debug/zenfrog-cli"
export ZENFROG_INDEX='/absolute/path/to/lance.journal-app'
export ZENFROG_EXCLUDE_DIRS='/absolute/path/to/Excluded' # OS path list, : on macOS
export ZENFROG_PRIVATE_TAGS='health,work/hr' # comma separated
"$bin" journal_stats
"$bin" search '{"query":"sleep","limit":5}'
"$bin" read_entry '{"id":"ID_FROM_SEARCH"}'
```

`list_entries` and `list_tags` accept `{"limit":10}`. `search_logs` takes the same arguments as `search`. `get_tag` takes `{"tag":"work"}`. Previews are at most 320 characters, with 1–50 results per request. Use `read_entry` for full entries or logs.

To enable for a trusted Pi project only, run this from that project with the variables above still set. Keep the generated configuration private.

```sh
pi mcp add -l journal --env ZENFROG_INDEX="$ZENFROG_INDEX" \
  --env ZENFROG_EXCLUDE_DIRS="$ZENFROG_EXCLUDE_DIRS" \
  --env ZENFROG_PRIVATE_TAGS="$ZENFROG_PRIVATE_TAGS" -- "$bin" mcp
```

Run `/reload` then `/mcp` in Pi. The server uses stdio only. Restart it after changing launch permissions.

### Search

`search` and `list_entries` accept `{"query":"sleep","start":"2025-01-01","end":"2025-12-31","tags":["health"],"type":"daily","mode":"keyword"}`. All filters are optional. Dates are inclusive and all tags must match (including descendants). `surrounding_entries` takes a daily entry ID. `search_logs` and `search_chats` are keyword-only.

For chronological keyword results use `"ascending":true`. Pass `next_after` as `after` with unchanged filters until null. Restart if the index changes. `examined` counts visible candidates after metadata filters, `matching` counts matches before paging. Gap counts refer to days **without a matching daily entry**, not proof that nothing happened. Evergreen dates are file modification dates, not journal days.

Keyword tools also accept `{"group_by":"month","split_at":"2025-07-01","sample":true,"limit":12}`. Counts cover all matching records before paging. `group_by` accepts `month` or `year`; `split_at` compares before vs. on/after the date. Sampling returns the first match in sort order per nonempty equal-duration bucket, not a random or exhaustive sample.

- `ZENFROG_ALLOW_CHATS=1` enables chat previews. Exclusions apply to thread tags, **not quotes in messages**.
- `ZENFROG_ALLOW_REMOTE_EMBEDDINGS=1` permits `semantic` and `hybrid` to send query text to Google. Set `GOOGLE_API_KEY` and ensure `ZENFROG_EMBEDDING_MODEL` matches the existing index. Hybrid combines vector and literal ranks. Ranked results are candidates, not verified mentions.

## Recommended IDE Setup

- [VS Code](https://code.visualstudio.com/) + [Tauri](https://marketplace.visualstudio.com/items?itemName=tauri-apps.tauri-vscode) + [rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer)
