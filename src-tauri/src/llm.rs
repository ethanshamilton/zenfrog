use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

use chrono::Local;
use futures::future::join_all;

use crate::{
    agent_runtime::{
        AgentState, Budgets, Coverage, EvidenceCandidate, EvidenceItem, TerminationReason,
        ToolCall, ToolOutcome,
    },
    ai,
    baml_client::{
        async_client::{BamlAsyncClient, B},
        types::{SearchOptions as BamlSearchOptions, Union2ContinueGatheringOrFinishGathering},
    },
    db::Db,
    models::{
        ChatRequest, ChatResponse, Entry, EvidenceReport, LogEvent, Message, MessageContextEntry,
        MessageContextLogEvent, MessageMetadata, MessageModelMetadata, MessagePersonalityMetadata,
        RetrievedDoc, SearchIteration, SourceRef,
    },
};

const DEFAULT_LIMIT: usize = 5;
const MAX_CONTEXT_BYTES: usize = 48_000;

#[derive(Debug, Clone)]
struct Personality {
    title: String,
    description: String,
    prompt: String,
}

fn custom_instructions_path() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    [
        cwd.join("CUSTOM_INSTRUCTIONS.md"),
        cwd.join("..").join("CUSTOM_INSTRUCTIONS.md"),
        cwd.join("..").join("..").join("CUSTOM_INSTRUCTIONS.md"),
    ]
    .into_iter()
    .find(|path| path.exists())
}

pub fn load_custom_instructions() -> String {
    custom_instructions_path()
        .and_then(|path| fs::read_to_string(path).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn personality_dir() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ZENFROG_PERSONALITY_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    {
        return Some(path);
    }

    std::env::var_os("ZENFROG_JOURNAL_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .and_then(|path| path.parent().map(|parent| parent.join("Personalities")))
}

fn split_frontmatter(text: &str) -> (HashMap<String, String>, String) {
    if !text.starts_with("---") {
        return (HashMap::new(), text.to_string());
    }

    let mut lines = text.lines();
    let _ = lines.next();
    let mut frontmatter = HashMap::new();
    let mut body_lines = Vec::new();
    let mut in_frontmatter = true;

    for line in lines {
        if in_frontmatter && line.trim() == "---" {
            in_frontmatter = false;
            continue;
        }

        if in_frontmatter {
            if let Some((key, value)) = line.split_once(':') {
                frontmatter.insert(
                    key.trim().to_string(),
                    value.trim().trim_matches(['\"', '\'']).to_string(),
                );
            }
        } else {
            body_lines.push(line);
        }
    }

    if in_frontmatter {
        (HashMap::new(), text.to_string())
    } else {
        (frontmatter, body_lines.join("\n"))
    }
}

fn load_personalities() -> Vec<Personality> {
    let Some(dir) = personality_dir() else {
        return vec![];
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        eprintln!(
            "[llm] personality directory not found/readable: {}",
            dir.display()
        );
        return vec![];
    };

    let mut paths = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("md"))
        .collect::<Vec<_>>();
    paths.sort();

    paths
        .into_iter()
        .filter_map(|path| load_personality_file(&path))
        .collect()
}

fn load_personality_file(path: &Path) -> Option<Personality> {
    let content = fs::read_to_string(path)
        .map_err(|err| {
            eprintln!("[llm] failed to read personality {}: {err}", path.display());
            err
        })
        .ok()?;
    let (frontmatter, body) = split_frontmatter(&content);
    let description = frontmatter.get("description")?.trim().to_string();
    let prompt = body.trim().to_string();

    if description.is_empty() || prompt.is_empty() {
        eprintln!(
            "[llm] skipping personality missing description or body: {}",
            path.display()
        );
        return None;
    }

    Some(Personality {
        title: path.file_stem()?.to_string_lossy().to_string(),
        description,
        prompt,
    })
}

async fn classify_personality(query: &str, client: &BamlAsyncClient) -> Option<Personality> {
    let personalities = load_personalities();
    if personalities.is_empty() {
        return None;
    }

    let options = personalities
        .iter()
        .map(|p| format!("- {}: {}", p.title, p.description))
        .collect::<Vec<_>>()
        .join("\n");

    let selected = client
        .PersonalityClassifier
        .call(query, options.as_str())
        .await
        .ok()?
        .trim()
        .to_string();

    personalities
        .into_iter()
        .find(|p| p.title.eq_ignore_ascii_case(&selected))
}

fn selected_client(req: &ChatRequest) -> Option<String> {
    if req.provider.trim().is_empty() || req.model.trim().is_empty() {
        None
    } else {
        Some(format!("{}/{}", req.provider.trim(), req.model.trim()))
    }
}

fn is_openrouter_request(req: &ChatRequest) -> bool {
    req.provider.trim().eq_ignore_ascii_case("openrouter")
}

fn moonshot_client_registry(req: &ChatRequest) -> Result<baml::ClientRegistry, String> {
    let api_key = std::env::var("MOONSHOT_API_KEY")
        .map_err(|_| "MOONSHOT_API_KEY is required for Moonshot AI models".to_string())?;

    let mut registry = baml::ClientRegistry::new();
    registry.add_llm_client(
        "ZenfrogMoonshot",
        "openai-generic",
        HashMap::from([
            (
                "base_url".to_string(),
                serde_json::json!("https://api.moonshot.ai/v1"),
            ),
            ("model".to_string(), serde_json::json!(req.model.trim())),
            ("api_key".to_string(), serde_json::json!(api_key)),
        ]),
    );
    registry.set_primary_client("ZenfrogMoonshot");
    Ok(registry)
}

fn is_moonshot_request(req: &ChatRequest) -> bool {
    req.provider.trim().eq_ignore_ascii_case("moonshot")
}

fn openrouter_client_registry(req: &ChatRequest) -> Result<baml::ClientRegistry, String> {
    let api_key = std::env::var("OPENROUTER_API_KEY")
        .map_err(|_| "OPENROUTER_API_KEY is required for OpenRouter models".to_string())?;
    let app_url = std::env::var("ZENFROG_OPENROUTER_APP_URL")
        .unwrap_or_else(|_| "https://zenfrog.local".to_string());
    let app_title =
        std::env::var("ZENFROG_OPENROUTER_APP_TITLE").unwrap_or_else(|_| "Zenfrog".to_string());
    let app_categories = std::env::var("ZENFROG_OPENROUTER_APP_CATEGORIES")
        .unwrap_or_else(|_| "personal-agent,writing-assistant".to_string());

    let mut registry = baml::ClientRegistry::new();
    registry.add_llm_client(
        "ZenfrogOpenRouter",
        "openrouter",
        HashMap::from([
            ("model".to_string(), serde_json::json!(req.model.trim())),
            ("api_key".to_string(), serde_json::json!(api_key)),
            (
                "headers".to_string(),
                serde_json::json!({
                    "HTTP-Referer": app_url,
                    "X-OpenRouter-Title": app_title,
                    "X-OpenRouter-Categories": app_categories,
                }),
            ),
        ]),
    );
    registry.set_primary_client("ZenfrogOpenRouter");
    Ok(registry)
}

fn request_baml_client(req: &ChatRequest) -> Result<BamlAsyncClient, String> {
    if is_openrouter_request(req) {
        let registry = openrouter_client_registry(req)?;
        Ok(B.with_client_registry(&registry))
    } else if is_moonshot_request(req) {
        let registry = moonshot_client_registry(req)?;
        Ok(B.with_client_registry(&registry))
    } else if let Some(client) = selected_client(req) {
        Ok(B.with_client(client))
    } else {
        Ok(B.clone())
    }
}

fn format_message_values(values: &[serde_json::Value]) -> Vec<String> {
    values
        .iter()
        .map(|msg| {
            let role = msg
                .get("role")
                .or_else(|| msg.get("sender"))
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_uppercase();
            let content = msg
                .get("content")
                .or_else(|| msg.get("text"))
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            format!("[{role}]: {content}")
        })
        .collect()
}

fn format_messages(messages: &[Message], request_history: Option<&[serde_json::Value]>) -> String {
    let mut lines = messages
        .iter()
        .map(|msg| format!("[{}]: {}", msg.role.to_uppercase(), msg.content))
        .collect::<Vec<_>>();

    if let Some(history) = request_history {
        lines.extend(format_message_values(history));
    }

    lines.join("\n\n")
}

fn entry_to_context(entry: &Entry, distance: Option<f64>, source: &str) -> MessageContextEntry {
    MessageContextEntry {
        entry_id: if entry.entry_id.is_empty() {
            None
        } else {
            Some(entry.entry_id.clone())
        },
        date: Some(entry.date.clone()),
        title: entry.title.clone(),
        entry_type: entry.entry_type.clone(),
        text: Some(entry.text.clone()),
        tags: entry.tags.clone(),
        distance,
        source: source.to_string(),
    }
}

fn log_event_to_context(event: &LogEvent, source: &str) -> MessageContextLogEvent {
    MessageContextLogEvent {
        log_event_id: event.log_event_id.clone(),
        datetime: event.datetime.clone(),
        text: Some(event.text.clone()),
        tags: event.tags.clone(),
        source: source.to_string(),
    }
}

fn format_entries(entries: &[MessageContextEntry]) -> String {
    entries
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            format!(
                "<ENTRY index=\"{}\" date=\"{}\" title=\"{}\" type=\"{}\" source=\"{}\">\nTags: {}\n{}\n</ENTRY>",
                idx + 1,
                entry.date.as_deref().unwrap_or(""),
                entry.title,
                entry.entry_type,
                entry.source,
                entry.tags.join(", "),
                entry.text.as_deref().unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn docs_from_context(entries: &[MessageContextEntry]) -> Vec<RetrievedDoc> {
    entries
        .iter()
        .map(|ctx| RetrievedDoc {
            entry: Entry {
                entry_id: ctx.entry_id.clone().unwrap_or_default(),
                date: ctx.date.clone().unwrap_or_default(),
                title: ctx.title.clone(),
                text: ctx.text.clone().unwrap_or_default(),
                tags: ctx.tags.clone(),
                embedding: None,
                entry_type: ctx.entry_type.clone(),
            },
            distance: ctx.distance,
        })
        .collect()
}

async fn load_chat_history(db: &Db, req: &ChatRequest) -> Result<Vec<Message>, String> {
    match &req.thread_id {
        Some(thread_id) if !thread_id.trim().is_empty() => db
            .get_thread_messages(thread_id.clone())
            .await
            .map_err(|err| err.to_string()),
        _ => Ok(vec![]),
    }
}

async fn initial_context(
    db: &Db,
    req: &ChatRequest,
    client: &BamlAsyncClient,
    current_date: &str,
) -> Result<(Vec<MessageContextEntry>, Vec<SearchIteration>), String> {
    let mut context = Vec::new();
    let mut trace = Vec::new();

    if let Some(values) = &req.existing_docs {
        for value in values {
            let maybe_entry = value
                .get("entry")
                .cloned()
                .or_else(|| Some(value.clone()))
                .and_then(|v| serde_json::from_value::<Entry>(v).ok());
            if let Some(entry) = maybe_entry {
                let distance = value.get("distance").and_then(|v| v.as_f64());
                context.push(entry_to_context(&entry, distance, "existing_docs"));
            }
        }

        if !context.is_empty() {
            trace.push(SearchIteration {
                iteration: 0,
                tool: "EXISTING_DOCS".to_string(),
                reasoning: "Reused relevant documents supplied by the frontend.".to_string(),
                query: Some(req.query.clone()),
                results_count: context.len() as i32,
                new_entries_added: context.len() as i32,
            });
            return Ok((context, trace));
        }
    }

    let search_mode = client
        .IntentClassifier
        .call(req.query.as_str(), current_date)
        .await
        .unwrap_or(BamlSearchOptions::RECENT);

    match search_mode {
        BamlSearchOptions::VECTOR => {
            let limit = req.top_k.unwrap_or(DEFAULT_LIMIT as i32).max(1) as usize;
            match ai::embed_text(&req.query).await {
                Ok(embedding) => {
                    let results = db
                        .get_similar_entries(embedding, limit, None)
                        .await
                        .map_err(|err| err.to_string())?;
                    for (entry, distance) in &results {
                        context.push(entry_to_context(entry, Some(*distance), "vector_search"));
                    }
                    trace.push(SearchIteration {
                        iteration: 0,
                        tool: "VECTOR".to_string(),
                        reasoning: "Intent classifier selected vector search.".to_string(),
                        query: Some(req.query.clone()),
                        results_count: results.len() as i32,
                        new_entries_added: results.len() as i32,
                    });
                }
                Err(err) => {
                    eprintln!(
                        "[llm] vector search embedding failed, falling back to recent: {err}"
                    );
                }
            }
        }
        BamlSearchOptions::RECENT => {}
    }

    if context.is_empty() {
        let limit = req.top_k.unwrap_or(7).max(1) as usize;
        let entries = db
            .get_recent_entries(limit)
            .await
            .map_err(|err| err.to_string())?;
        context.extend(
            entries
                .iter()
                .map(|entry| entry_to_context(entry, None, "recent_entries")),
        );
        trace.push(SearchIteration {
            iteration: 0,
            tool: "RECENT".to_string(),
            reasoning: "Intent classifier selected recent-entry retrieval or vector search was unavailable.".to_string(),
            query: Some(req.query.clone()),
            results_count: context.len() as i32,
            new_entries_added: context.len() as i32,
        });
    }

    Ok((context, trace))
}

fn response_metadata(
    req: &ChatRequest,
    personality: Option<&Personality>,
    context_entries: Vec<MessageContextEntry>,
    context_logs: Vec<MessageContextLogEvent>,
    retrieval_trace: Vec<SearchIteration>,
) -> MessageMetadata {
    MessageMetadata {
        evidence: None,
        model: MessageModelMetadata {
            provider: req.provider.clone(),
            model: req.model.clone(),
        },
        personality: personality.map(|p| MessagePersonalityMetadata {
            title: Some(p.title.clone()),
            description: Some(p.description.clone()),
            prompt: Some(p.prompt.clone()),
        }),
        context_entries,
        context_logs,
        context_chats: vec![],
        retrieval_trace,
    }
}

pub async fn generate_thread_title(messages: &[Message]) -> Result<String, String> {
    if messages.is_empty() {
        return Ok("Untitled".to_string());
    }

    let formatted = messages
        .iter()
        .map(|m| format!("[{}]: {}", m.role.to_uppercase(), m.content))
        .collect::<Vec<_>>()
        .join("\n\n");
    let title = B
        .GenerateThreadTitle
        .call(formatted.as_str())
        .await
        .map_err(|err| err.to_string())?
        .trim()
        .trim_matches(['\"', '\''])
        .to_string();

    Ok(if title.is_empty() {
        "Untitled".to_string()
    } else {
        title
    })
}

pub async fn direct_chat(db: &Db, req: ChatRequest) -> Result<ChatResponse, String> {
    let current_date = Local::now().date_naive().to_string();
    let client = request_baml_client(&req)?;
    let history = load_chat_history(db, &req).await?;
    let mut messages = format_messages(&history, req.message_history.as_deref());
    messages.push_str(&format!("\n\n[USER]: <QUERY>{}</QUERY>", req.query));

    let (context_entries, trace) = initial_context(db, &req, &client, &current_date).await?;
    let entries = format_entries(&context_entries);
    let custom_instructions = load_custom_instructions();
    let personality = classify_personality(&req.query, &client).await;
    let personality_prompt = personality
        .as_ref()
        .map(|p| p.prompt.as_str())
        .unwrap_or_default();

    let response = client
        .DirectChat
        .call(
            messages.as_str(),
            entries.as_str(),
            custom_instructions.as_str(),
            personality_prompt,
            current_date.as_str(),
        )
        .await
        .map_err(|err| err.to_string())?;

    Ok(ChatResponse {
        response,
        docs: docs_from_context(&context_entries),
        thread_id: req.thread_id.clone(),
        message_metadata: Some(response_metadata(
            &req,
            personality.as_ref(),
            context_entries,
            vec![],
            trace,
        )),
    })
}

fn trace_to_string(trace: &[SearchIteration]) -> String {
    trace
        .iter()
        .map(|step| {
            format!(
                "Iteration {}: tool={} query={:?} reasoning={} results={} new_entries={}",
                step.iteration,
                step.tool,
                step.query,
                step.reasoning,
                step.results_count,
                step.new_entries_added
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn recent_history(history: &str) -> &str {
    let start = history.len().saturating_sub(12_000);
    &history[history.ceil_char_boundary(start)..]
}

#[derive(Default)]
struct SentEvidence {
    prompt: String,
    refs: Vec<SourceRef>,
    entries: Vec<MessageContextEntry>,
    logs: Vec<MessageContextLogEvent>,
}

fn evidence_context(state: &AgentState) -> SentEvidence {
    let mut sent = SentEvidence::default();
    let ranked = state.evidence.ranked_round_robin();
    let count = ranked.len();
    for (i, evidence) in ranked.into_iter().enumerate() {
        let sources = evidence
            .sources
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join(",");
        let (id, kind, date, title, tags, text) = match &evidence.item {
            EvidenceItem::Entry(e) => (
                format!("E{}", sent.entries.len() + 1),
                e.entry_type.as_str(),
                &e.date,
                e.title.as_str(),
                &e.tags,
                &e.text,
            ),
            EvidenceItem::Log(l) => (
                format!("L{}", sent.logs.len() + 1),
                "log",
                &l.datetime,
                "",
                &l.tags,
                &l.text,
            ),
        };
        let budget = (MAX_CONTEXT_BYTES - sent.prompt.len()) / (count - i);
        let mut excerpt = &text[..text.floor_char_boundary(budget.min(text.len()))];
        loop {
            let block = serde_json::json!({"id":id,"type":kind,"date":date,"title":title,"tags":tags,"needs":evidence.need_ids,"excerpted":excerpt.len()<text.len(),"text":excerpt}).to_string();
            if block.len() < budget {
                sent.refs.push(SourceRef {
                    label: id,
                    record_id: match &evidence.item {
                        EvidenceItem::Entry(e) => e.entry_id.clone(),
                        EvidenceItem::Log(l) => l.log_event_id.clone(),
                    },
                    digest: SourceRef::digest(date, title, text, tags),
                    excerpt_bytes: excerpt.len(),
                    cited: false,
                });
                sent.prompt.push_str(&block);
                sent.prompt.push('\n');
                match &evidence.item {
                    EvidenceItem::Entry(e) => {
                        let mut ctx = entry_to_context(e, evidence.distance, &sources);
                        ctx.text = Some(excerpt.to_owned());
                        sent.entries.push(ctx);
                    }
                    EvidenceItem::Log(l) => {
                        let mut ctx = log_event_to_context(l, &sources);
                        ctx.text = Some(excerpt.to_owned());
                        sent.logs.push(ctx);
                    }
                }
                break;
            }
            let Some(size) = excerpt.len().checked_sub(block.len() + 1 - budget) else {
                break;
            };
            excerpt = &excerpt[..excerpt.floor_char_boundary(size)];
        }
    }
    sent
}

fn validate_citations(response: &str, sources: &mut [SourceRef]) -> String {
    regex::Regex::new(r"\[([EL][0-9]+)\]")
        .unwrap()
        .replace_all(response, |caps: &regex::Captures<'_>| {
            if let Some(source) = sources.iter_mut().find(|s| s.label == caps[1]) {
                source.cited = true;
                format!("[{}](#source-{})", source.label, source.label)
            } else {
                "[source unavailable]".into()
            }
        })
        .into_owned()
}

#[test]
fn excerpts_do_not_displace_later_sources() {
    let mut state = AgentState::new(vec![("a".into(), "logs".into())], Budgets::default());
    let call = ToolCall::RecentLogs {
        need_id: "a".into(),
        limit: 2,
        reasoning: String::new(),
    };
    let logs = ["🐸".repeat(20_000), "later".into()]
        .into_iter()
        .enumerate()
        .map(|(i, text)| EvidenceCandidate {
            item: EvidenceItem::Log(LogEvent {
                log_event_id: i.to_string(),
                datetime: "2025-01-01".into(),
                text,
                tags: vec![],
            }),
            distance: None,
        })
        .collect();
    state.evidence.add(&call, logs, 2);
    let mut sent = evidence_context(&state);
    assert_eq!(
        validate_citations("[L1] [E9]", &mut sent.refs),
        "[L1](#source-L1) [source unavailable]"
    );
    assert!(sent.refs[0].cited && !sent.refs[1].cited);
    assert!(sent.prompt.len() <= MAX_CONTEXT_BYTES);
    assert_eq!(sent.logs.len(), 2);
    assert_eq!(sent.logs[1].text.as_deref(), Some("later"));
    for (line, log) in sent.prompt.lines().zip(sent.logs) {
        let value: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(value["text"].as_str(), log.text.as_deref());
    }
}

fn evidence_review_summary(state: &AgentState) -> String {
    state
        .evidence
        .ranked_round_robin()
        .into_iter()
        .take(24)
        .enumerate()
        .map(|(i, evidence)| {
            let (kind, date, text) = match &evidence.item {
                EvidenceItem::Entry(entry) => ("entry", entry.date.as_str(), entry.text.as_str()),
                EvidenceItem::Log(event) => ("log", event.datetime.as_str(), event.text.as_str()),
            };
            let excerpt = text.chars().take(500).collect::<String>();
            format!(
                "{} kind={} date={} needs={} sources={} score={:.5}\n{}",
                i + 1,
                kind,
                date,
                evidence
                    .need_ids
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(","),
                evidence
                    .sources
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(","),
                evidence.score,
                excerpt,
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

async fn execute_agent_tool(db: &Db, call: ToolCall) -> ToolOutcome {
    let result: Result<Vec<EvidenceCandidate>, String> = async {
        let candidates = match &call {
            ToolCall::Vector {
                query,
                date_range,
                limit,
                ..
            } => {
                let embedding = ai::embed_text(query).await?;
                db.get_similar_entries(embedding, *limit, date_range.clone())
                    .await
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .map(|(entry, distance)| EvidenceCandidate {
                        item: EvidenceItem::Entry(entry),
                        distance: Some(distance),
                    })
                    .collect()
            }
            ToolCall::RecentEntries { limit, .. } => db
                .get_recent_entries(*limit)
                .await
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|entry| EvidenceCandidate {
                    item: EvidenceItem::Entry(entry),
                    distance: None,
                })
                .collect(),
            ToolCall::DateRange {
                start, end, limit, ..
            } => db
                .get_entries_by_date_range(start.clone(), end.clone(), Some(*limit))
                .await
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|entry| EvidenceCandidate {
                    item: EvidenceItem::Entry(entry),
                    distance: None,
                })
                .collect(),
            ToolCall::RecentLogs { limit, .. } => db
                .get_recent_log_events(*limit)
                .await
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|event| EvidenceCandidate {
                    item: EvidenceItem::Log(event),
                    distance: None,
                })
                .collect(),
            ToolCall::LogDateRange {
                start, end, limit, ..
            } => db
                .get_log_events_by_date_range(start.clone(), end.clone(), Some(*limit), None)
                .await
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|event| EvidenceCandidate {
                    item: EvidenceItem::Log(event),
                    distance: None,
                })
                .collect(),
            ToolCall::LogTag { tag, limit, .. } => db
                .get_log_events_by_tags(vec![tag.clone()], Some(*limit))
                .await
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|event| EvidenceCandidate {
                    item: EvidenceItem::Log(event),
                    distance: None,
                })
                .collect(),
        };
        Ok(candidates)
    }
    .await;
    match result {
        Ok(results) => ToolOutcome {
            call,
            results,
            error: None,
        },
        Err(error) => ToolOutcome {
            call,
            results: vec![],
            error: Some(error),
        },
    }
}

pub async fn agent_chat<F>(mut emit: F, db: &Db, req: ChatRequest) -> Result<ChatResponse, String>
where
    F: FnMut(SearchIteration) -> Result<(), String>,
{
    let current_date = Local::now().date_naive().to_string();
    let client = request_baml_client(&req)?;
    let mut budgets = Budgets::default();
    budgets.per_call_limit = req.top_k.unwrap_or(DEFAULT_LIMIT as i32).clamp(1, 10) as usize;

    let history = load_chat_history(db, &req).await?;
    let history = format_messages(&history, req.message_history.as_deref());
    let messages = recent_history(&history);
    let question = format!(
        "Conversation for resolving references only:\n{messages}\nCurrent question: {}",
        req.query
    );
    let plan = client
        .AgentPlanner
        .call(
            question.as_str(),
            current_date.as_str(),
            budgets.max_batch as i64,
            budgets.per_call_limit as i64,
        )
        .await
        .map_err(|err| err.to_string())?;
    let mut seen_needs = std::collections::HashSet::new();
    let needs = plan
        .needs
        .into_iter()
        .filter(|need| {
            !need.id.trim().is_empty()
                && !need.question.trim().is_empty()
                && seen_needs.insert(need.id.clone())
        })
        .map(|need| (need.id, need.question))
        .collect::<Vec<_>>();
    if needs.is_empty() {
        return Err("agent planner returned no valid information needs".to_string());
    }
    let mut state = AgentState::new(needs, budgets);
    let mut batch = state.validate_batch(plan.calls.into_iter().map(ToolCall::from_baml).collect());
    if batch.is_empty() {
        state.termination = Some(TerminationReason::NoValidCalls);
    }

    while state.termination.is_none() {
        // join_all preserves input order, so state and frontend events remain deterministic.
        let outcomes = join_all(
            std::mem::take(&mut batch)
                .into_iter()
                .map(|call| execute_agent_tool(db, call)),
        )
        .await;
        for step in state.apply_batch(outcomes) {
            emit(step)?;
        }
        if state.termination.is_some() {
            break;
        }

        let evidence_summary = evidence_review_summary(&state);
        let review = client
            .AgentReviewer
            .call(
                question.as_str(),
                current_date.as_str(),
                state.needs_summary().as_str(),
                evidence_summary.as_str(),
                state.attempts_summary().as_str(),
                state.source_summary().as_str(),
                state.budgets.max_batch as i64,
                state.budgets.per_call_limit as i64,
            )
            .await
            .map_err(|err| err.to_string())?;
        state.update_coverage(
            review
                .coverage
                .into_iter()
                .map(|item| (item.need_id, Coverage::from(item.coverage), item.rationale))
                .collect(),
        );
        match review.decision {
            Union2ContinueGatheringOrFinishGathering::FinishGathering(done) => {
                state.termination = Some(TerminationReason::ModelFinish(done.reason));
            }
            Union2ContinueGatheringOrFinishGathering::ContinueGathering(next) => {
                batch =
                    state.validate_batch(next.calls.into_iter().map(ToolCall::from_baml).collect());
                if batch.is_empty() {
                    state.termination = Some(TerminationReason::NoValidCalls);
                }
            }
        }
    }

    let evidence = evidence_context(&state);
    let trace = trace_to_string(&state.trace);
    let coverage = state.coverage_summary();
    let termination = state
        .termination
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_else(|| "gathering completed".to_string());
    let custom_instructions = load_custom_instructions();
    let personality = classify_personality(&req.query, &client).await;
    let personality_prompt = personality
        .as_ref()
        .map(|p| p.prompt.as_str())
        .unwrap_or_default();
    let response = client
        .AgentSynthesizer
        .call(
            req.query.as_str(),
            messages,
            evidence.prompt.as_str(),
            coverage.as_str(),
            termination.as_str(),
            trace.as_str(),
            custom_instructions.as_str(),
            personality_prompt,
            current_date.as_str(),
        )
        .await
        .map_err(|err| err.to_string())?;

    let mut sent = evidence.refs;
    let response = validate_citations(&response, &mut sent);
    let mut metadata = response_metadata(
        &req,
        personality.as_ref(),
        evidence.entries,
        evidence.logs,
        state.trace,
    );
    metadata.evidence = Some(EvidenceReport {
        retrieved: state.evidence.len(),
        sent,
        coverage,
        termination,
        failed_tools: state
            .attempts
            .iter()
            .filter(|a| a.error.is_some())
            .map(|a| a.tool.clone())
            .collect(),
    });
    Ok(ChatResponse {
        response,
        docs: docs_from_context(&metadata.context_entries),
        thread_id: req.thread_id.clone(),
        message_metadata: Some(metadata),
    })
}
