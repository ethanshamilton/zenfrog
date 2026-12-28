use super::*;
use chrono::NaiveDate;
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    Entries,
    Logs,
    Chats,
}

#[derive(Default, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Keyword,
    Semantic,
    Hybrid,
}

#[derive(Default, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Search {
    pub query: Option<String>,
    /// Inclusive ISO date (YYYY-MM-DD).
    start: Option<String>,
    /// Inclusive ISO date (YYYY-MM-DD).
    end: Option<String>,
    /// All required tags; includes descendants.
    tags: Vec<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    /// Semantic and hybrid send query text to Google if enabled at launch.
    mode: Mode,
    limit: Option<usize>,
    /// Previous page's next_after, using identical filters.
    after: Option<String>,
    /// Oldest first for keyword queries.
    ascending: bool,
    /// Count all keyword matches by month or year before pagination.
    group_by: Option<String>,
    /// Compare matches before this date with matches on or after it within the search range.
    split_at: Option<String>,
    /// Return one match per nonempty time bucket instead of a page. Limit sets bucket count.
    sample: bool,
}

pub(super) fn date_basis(kind: &str) -> &'static str {
    match kind {
        "daily" => "journal_day",
        "evergreen" => "file_modified_utc",
        _ => "event_timestamp",
    }
}

fn preview(e: &Entry) -> Value {
    json!({"date_basis":date_basis(&e.entry_type),"date":e.date,"id":e.entry_id,"type":e.entry_type,"title":excerpt(&e.title),"tags":e.tags,"preview":excerpt(&e.text)})
}

impl Reader {
    async fn chats(&self) -> DbResult<Vec<Entry>> {
        let conn = &self.index.conn;
        let names = conn.table_names().execute().await?;
        if !["messages", "threads"]
            .iter()
            .all(|name| names.iter().any(|n| n == name))
        {
            return Ok(vec![]);
        }
        let threads = conn.open_table("threads").execute().await?;
        let batches = threads
            .query()
            .execute()
            .await?
            .try_collect::<Vec<_>>()
            .await?;
        let permitted = threads_from_batches(&batches)?
            .into_iter()
            .filter(|t| {
                self.access
                    .allows(None, t.tags.as_deref().unwrap_or_default())
            })
            .map(|t| (t.thread_id, (t.title, t.tags.unwrap_or_default())))
            .collect::<HashMap<_, _>>();
        let messages = conn.open_table("messages").execute().await?;
        let batches = messages
            .query()
            .execute()
            .await?
            .try_collect::<Vec<_>>()
            .await?;
        Ok(messages_from_batches(&batches)?
            .into_iter()
            .filter_map(|m| {
                let (title, tags) = permitted.get(&m.thread_id)?;
                Some(Entry {
                    entry_id: opaque("chat", &m.message_id),
                    date: m.timestamp,
                    title: title.clone(),
                    text: m.content,
                    tags: tags.clone(),
                    entry_type: "chat".into(),
                    embedding: None,
                })
            })
            .collect())
    }

    pub async fn surrounding(&self, id: &str) -> DbResult<Value> {
        let mut entries = self.entries().await?;
        entries.retain(|e| e.entry_type == "daily");
        entries.sort_by(|a, b| (&a.date, &a.entry_id).cmp(&(&b.date, &b.entry_id)));
        let Some(i) = entries.iter().position(|e| e.entry_id == id) else {
            return Ok(json!({"error":"daily entry not found"}));
        };
        Ok(
            json!({"results": entries[i.saturating_sub(2)..(i+3).min(entries.len())].iter().map(preview).collect::<Vec<_>>() }),
        )
    }

    async fn vector_order(&self, entries: &[Entry], query: &str) -> DbResult<Vec<String>> {
        let vector = crate::ai::embed_text(query)
            .await
            .map_err(|_| DbError::InvalidData("embedding request failed".into()))?
            .into_iter()
            .map(|v| v as f32)
            .collect::<Vec<_>>();
        let table = self.index.conn.open_table("journal").execute().await?;
        // ponytail: materialize allowed IDs for a personal index; push down equivalent ACL filters for large collections.
        let allowed = entries
            .iter()
            .map(|e| format!("'{}'", escape_sql(&e.entry_id)))
            .collect::<Vec<_>>()
            .join(",");
        let mut stream = table
            .query()
            .only_if(format!("entry_id IN ({allowed})"))
            .select(Select::columns(&["entry_id"]))
            .limit(entries.len())
            .nearest_to(vector.as_slice())?
            .distance_type(DistanceType::Cosine)
            .bypass_vector_index()
            .execute()
            .await?;
        let mut order = vec![];
        while let Some(batch) = stream.try_next().await? {
            let ids = string_column(&batch, "entry_id")?;
            order.extend((0..batch.num_rows()).map(|i| ids.value(i).to_owned()));
        }
        Ok(order)
    }

    pub async fn search(&self, p: Search, source: Source) -> DbResult<Value> {
        let Some(limit) = limit(p.limit) else {
            return Ok(json!({"error":"limit must be 1–50"}));
        };
        let query = p.query.as_deref().unwrap_or_default().trim();
        if (p.query.is_some() || p.mode != Mode::Keyword)
            && (query.is_empty() || query.len() > 4096)
        {
            return Ok(json!({"error":"expected 1–4096 bytes of search text"}));
        }
        if p.mode != Mode::Keyword && (source != Source::Entries || !self.access.remote_embeddings)
        {
            return Ok(
                json!({"error":"semantic search requires journal entries and explicit embedding permission"}),
            );
        }
        if (p.group_by.is_some() || p.split_at.is_some() || p.sample) && p.mode != Mode::Keyword {
            return Ok(json!({"error":"counts and sampling require keyword mode"}));
        }
        if p.sample && p.after.is_some() {
            return Ok(json!({"error":"samples cannot be paginated"}));
        }
        if [&p.start, &p.end, &p.split_at]
            .into_iter()
            .flatten()
            .any(|d| d.len() != 10 || d.parse::<NaiveDate>().is_err())
            || matches!((&p.start,&p.end),(Some(a),Some(b)) if a>b)
        {
            return Ok(json!({"error":"invalid date range"}));
        }
        let tags = p
            .tags
            .iter()
            .map(|t| validate_taxonomy_tag(t))
            .collect::<DbResult<Vec<_>>>()?;
        let mut entries = match source {
            Source::Entries => self.raw_entries().await?,
            Source::Logs => self
                .logs()
                .await?
                .into_iter()
                .map(|l| Entry {
                    entry_id: l.log_event_id,
                    date: l.datetime,
                    title: String::new(),
                    text: l.text,
                    tags: l.tags,
                    entry_type: "log".into(),
                    embedding: None,
                })
                .collect(),
            Source::Chats if self.access.chats => self.chats().await?,
            Source::Chats => return Ok(json!({"error":"chat access disabled"})),
        };
        entries.retain(|e| {
            let day = e.date.get(..10).unwrap_or_default();
            p.start.as_deref().is_none_or(|s| day >= s)
                && p.end.as_deref().is_none_or(|s| day <= s)
                && p.kind.as_ref().is_none_or(|k| k == &e.entry_type)
                && tags.iter().all(|t| {
                    e.tags
                        .iter()
                        .filter_map(|s| normalize_tag(s))
                        .any(|s| is_tag_or_descendant(&s, t))
                })
        });
        let examined = entries.len();
        let q = query.to_lowercase();
        let literal = |e: &Entry| {
            q.is_empty()
                || e.title.to_lowercase().contains(&q)
                || e.text.to_lowercase().contains(&q)
        };
        let vectors = if p.mode != Mode::Keyword && !entries.is_empty() {
            self.vector_order(&entries, query).await?
        } else {
            vec![]
        };
        if source == Source::Entries {
            for e in &mut entries {
                e.entry_id = opaque("entry", &e.entry_id);
            }
        }
        entries.sort_by(|a, b| {
            let date_order = if p.ascending {
                a.date.cmp(&b.date)
            } else {
                b.date.cmp(&a.date)
            };
            date_order.then(a.entry_id.cmp(&b.entry_id))
        });
        if p.mode == Mode::Keyword {
            entries.retain(literal);
        } else {
            let mut scores = HashMap::new();
            for (rank, id) in vectors.iter().enumerate() {
                scores.insert(opaque("entry", id), 1.0 / (61.0 + rank as f64));
            }
            if p.mode == Mode::Hybrid {
                for (rank, e) in entries.iter().filter(|e| literal(e)).enumerate() {
                    *scores.entry(e.entry_id.clone()).or_default() += 1.0 / (61.0 + rank as f64);
                }
            }
            entries.retain(|e| scores.contains_key(&e.entry_id));
            entries.sort_by(|a, b| scores[&b.entry_id].total_cmp(&scores[&a.entry_id]));
        }
        let groups = if let Some(unit) = p.group_by.as_deref() {
            let width = match unit {
                "month" => 7,
                "year" => 4,
                _ => return Ok(json!({"error":"group_by must be month or year"})),
            };
            let mut counts = BTreeMap::new();
            for e in &entries {
                *counts
                    .entry(e.date.get(..width).unwrap_or("unknown"))
                    .or_insert(0usize) += 1;
            }
            Some(counts)
        } else {
            None
        };
        let comparison = p.split_at.as_deref().map(|split| {
            let before = entries.iter().filter(|e| e.date.as_str() < split).count();
            json!({"split_at":split,"before":before,"on_or_after":entries.len()-before})
        });
        let offset = match p.after.as_deref() {
            None => 0,
            Some(id) => match entries.iter().position(|e| e.entry_id == id) {
                Some(i) => i + 1,
                None => return Ok(json!({"error":"cursor unavailable; restart pagination"})),
            },
        };
        let page = &entries[offset..(offset + limit).min(entries.len())];
        let more = !p.sample && offset + page.len() < entries.len();
        let next = page.last().filter(|_| more).map(|e| &e.entry_id);
        let results = if p.sample {
            let dated = entries
                .iter()
                .filter_map(|e| Some((e.date.get(..10)?.parse::<NaiveDate>().ok()?, e)))
                .collect::<Vec<_>>();
            let mut buckets = BTreeMap::new();
            if let (Some(min), Some(max)) = (
                dated.iter().map(|r| r.0).min(),
                dated.iter().map(|r| r.0).max(),
            ) {
                let start = p.start.as_ref().and_then(|s| s.parse().ok()).unwrap_or(min);
                let end = p.end.as_ref().and_then(|s| s.parse().ok()).unwrap_or(max);
                let span = (end - start).num_days() + 1;
                for (day, e) in dated {
                    let bucket = (day - start).num_days() * limit as i64 / span;
                    buckets.entry(bucket).or_insert(e);
                }
            }
            buckets.into_values().map(preview).collect::<Vec<_>>()
        } else {
            page.iter().map(preview).collect::<Vec<_>>()
        };
        let days = entries
            .iter()
            .filter(|e| e.entry_type == "daily")
            .filter_map(|e| e.date.parse::<NaiveDate>().ok())
            .collect::<BTreeSet<_>>();
        let first = p
            .start
            .as_ref()
            .and_then(|s| s.parse().ok())
            .or_else(|| days.first().copied());
        let last = p
            .end
            .as_ref()
            .and_then(|s| s.parse().ok())
            .or_else(|| days.last().copied());
        let gaps = first
            .zip(last)
            .filter(|_| source == Source::Entries && p.kind.as_deref().is_none_or(|k| k == "daily"))
            .map(|(a, b)| (b - a).num_days() + 1 - days.len() as i64);
        Ok(
            json!({"results":results,"matching":entries.len(),"examined":examined,"next_after":next,"truncated":more || (p.sample && results.len()<entries.len()),"days_without_matching_daily_entry":gaps,"sample":p.sample,"groups":groups,"comparison":comparison}),
        )
    }
}
