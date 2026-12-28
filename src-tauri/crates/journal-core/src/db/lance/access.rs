mod search;
use super::*;
pub use search::{Search, Source};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Component, Path};

/// Supplied by the operator, never deserialized from tool arguments.
pub struct Access {
    excluded: Vec<PathBuf>,
    private: Vec<String>,
    pub chats: bool,
    pub remote_embeddings: bool,
}

fn clean_absolute(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|c| c == Component::ParentDir)
}

impl Access {
    pub fn new(excluded: Vec<PathBuf>, tags: &[String]) -> DbResult<Self> {
        if !excluded.iter().all(|p| clean_absolute(p)) {
            return Err(DbError::InvalidData(
                "excluded directories must be absolute, without ..".into(),
            ));
        }
        let mut private = vec!["#private".to_string()];
        for tag in tags {
            private.push(validate_taxonomy_tag(tag)?.to_lowercase());
        }
        Ok(Self {
            excluded,
            private,
            chats: false,
            remote_embeddings: false,
        })
    }

    fn allows(&self, path: Option<&Path>, tags: &[String]) -> bool {
        if let Some(path) = path {
            if !self.excluded.is_empty()
                && (!clean_absolute(path) || self.excluded.iter().any(|dir| path.starts_with(dir)))
            {
                return false;
            }
        }
        tags.iter().all(|tag| {
            normalize_tag(tag).is_some_and(|t| {
                let lower = t.to_lowercase();
                !self
                    .private
                    .iter()
                    .any(|prefix| is_tag_or_descendant(&lower, prefix))
            })
        })
    }
}

fn opaque(kind: &str, id: &str) -> String {
    format!("{:x}", Sha256::digest(format!("{kind}\0{id}")))
}

pub struct Reader {
    index: ReadIndex,
    access: Access,
}

impl ReadIndex {
    pub fn reader(self, access: Access) -> Reader {
        Reader {
            index: self,
            access,
        }
    }
}

impl Reader {
    async fn entries(&self) -> DbResult<Vec<Entry>> {
        let mut entries = self.raw_entries().await?;
        for e in &mut entries {
            e.entry_id = opaque("entry", &e.entry_id);
        }
        Ok(entries)
    }

    async fn raw_entries(&self) -> DbResult<Vec<Entry>> {
        let table = self.index.conn.open_table("journal").execute().await?;
        let mut stream = table
            .query()
            .select(Select::columns(&[
                "entry_id",
                "date",
                "title",
                "text",
                "tags",
                "entry_type",
                "source_path",
            ]))
            .execute()
            .await?;
        let mut entries = Vec::new();
        while let Some(batch) = stream.try_next().await? {
            let paths = string_column(&batch, "source_path")?;
            let ids = string_column(&batch, "entry_id")?;
            let dates = string_column(&batch, "date")?;
            let titles = string_column(&batch, "title")?;
            let texts = string_column(&batch, "text")?;
            let types = string_column(&batch, "entry_type")?;
            let tags = list_string_column(&batch, "tags")?;
            for i in 0..batch.num_rows() {
                let tags = list_string_value(tags, i);
                if !self.access.allows(Some(Path::new(paths.value(i))), &tags) {
                    continue;
                }
                entries.push(Entry {
                    entry_id: string_value(ids, i),
                    date: string_value(dates, i),
                    title: string_value(titles, i),
                    text: string_value(texts, i),
                    tags,
                    entry_type: string_value(types, i),
                    embedding: None,
                });
            }
        }
        Ok(entries)
    }

    async fn logs(&self) -> DbResult<Vec<LogEvent>> {
        let conn = &self.index.conn;
        if !conn
            .table_names()
            .execute()
            .await?
            .iter()
            .any(|t| t == "log_events")
        {
            return Ok(vec![]);
        }
        let table = conn.open_table("log_events").execute().await?;
        let batches = table
            .query()
            .execute()
            .await?
            .try_collect::<Vec<_>>()
            .await?;
        let mut logs = log_events_from_batches(&batches)?;
        logs.retain(|log| self.access.allows(None, &log.tags));
        for log in &mut logs {
            log.log_event_id = opaque("log", &log.log_event_id);
        }
        Ok(logs)
    }
}

fn limit(n: Option<usize>) -> Option<usize> {
    Some(n.unwrap_or(10)).filter(|n| (1..=50).contains(n))
}

fn excerpt(text: &str) -> String {
    text.chars().take(320).collect()
}

impl Reader {
    pub async fn stats(&self) -> DbResult<Value> {
        let entries = self.entries().await?;
        let dates = entries
            .iter()
            .filter(|e| e.entry_type == "daily")
            .map(|e| &e.date);
        Ok(
            json!({"entries":entries.len(),"logs":self.logs().await?.len(),"first_daily":dates.clone().min(),"last_daily":dates.max()}),
        )
    }

    pub async fn read(&self, id: &str) -> DbResult<Value> {
        if let Some(e) = self.entries().await?.into_iter().find(|e| e.entry_id == id) {
            return Ok(
                json!({"id":id,"date_basis":search::date_basis(&e.entry_type),"date":e.date,"type":e.entry_type,"title":e.title,"text":e.text,"tags":e.tags}),
            );
        }
        if let Some(l) = self
            .logs()
            .await?
            .into_iter()
            .find(|l| l.log_event_id == id)
        {
            return Ok(
                json!({"id":id,"datetime":l.datetime,"type":"log","text":l.text,"tags":l.tags}),
            );
        }
        Ok(json!({"error":"not found"}))
    }

    pub async fn tags(&self, tag: Option<&str>, n: Option<usize>) -> DbResult<Value> {
        let Some(limit) = limit(n) else {
            return Ok(json!({"error":"limit must be 1–50"}));
        };
        let prefix = tag.map(validate_taxonomy_tag).transpose()?;
        let mut counts = BTreeMap::<String, usize>::new();
        let entries = self.entries().await?;
        let logs = self.logs().await?;
        for tags in entries
            .iter()
            .map(|e| &e.tags)
            .chain(logs.iter().map(|l| &l.tags))
        {
            for t in tags
                .iter()
                .filter_map(|t| normalize_tag(t))
                .collect::<BTreeSet<_>>()
            {
                if prefix.as_ref().is_none_or(|p| is_tag_or_descendant(&t, p)) {
                    *counts.entry(t).or_default() += 1;
                }
            }
        }
        let total = counts.len();
        let tags = counts.into_iter().take(limit).collect::<BTreeMap<_, _>>();
        Ok(json!({"tags":tags,"matching":total,"truncated":total>limit}))
    }
}

#[cfg(test)]
#[tokio::test]
async fn reader_excludes_private_rows_before_search_and_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let conn = lancedb::connect(dir.path().to_str().unwrap())
        .execute()
        .await
        .unwrap();
    let rows = ["shared", "private"].map(|tag| JournalRow {
        entry_id: format!("daily:/notes/{tag}"),
        date: "2025-02-01".into(),
        title: tag.into(),
        text: "sample".repeat(100),
        tags: vec![format!("#{tag}")],
        embedding: vec![1., 2.],
        entry_type: "daily".into(),
        source_path: format!("/notes/{tag}"),
        embedding_key: tag.into(),
        content_hash: tag.into(),
        source_mtime_ms: 0,
        indexed_at: String::new(),
    });
    conn.create_table("journal", journal_batch(&rows).unwrap())
        .execute()
        .await
        .unwrap();
    let reader = ReadIndex::open_existing(dir.path())
        .await
        .unwrap()
        .reader(Access::new(vec![], &[]).unwrap());
    let results = reader
        .search(
            serde_json::from_value(
                json!({"query":"SAMPLE", "start":"2025-02-01", "tags":["shared"], "type":"daily", "group_by":"month", "split_at":"2025-02-01", "sample":true}),
            )
            .unwrap(),
            Source::Entries,
        )
        .await
        .unwrap();
    assert_eq!(results["matching"], 1);
    assert_eq!(results["examined"], 1);
    assert_eq!(results["sample"], true);
    assert_eq!(results["groups"]["2025-02"], 1);
    assert_eq!(results["comparison"]["on_or_after"], 1);
    assert_eq!(results["days_without_matching_daily_entry"], 0);
    assert_eq!(results["results"][0]["date_basis"], "journal_day");
    for (args, source) in [
        (json!({"mode":"semantic","query":"sample"}), Source::Entries),
        (json!({}), Source::Chats),
    ] {
        assert!(reader
            .search(serde_json::from_value(args).unwrap(), source)
            .await
            .unwrap()["error"]
            .is_string());
    }
    let hit = &results["results"][0];
    assert_eq!(hit["preview"].as_str().unwrap().len(), 320);
    let full = reader.read(hit["id"].as_str().unwrap()).await.unwrap();
    assert_eq!(full["text"], rows[0].text);
    assert!(!full.to_string().contains("/notes/"));
    assert_eq!(
        reader
            .read(&opaque("entry", &rows[1].entry_id))
            .await
            .unwrap()["error"],
        "not found"
    );
    assert_eq!(reader.stats().await.unwrap()["entries"], 1);
    assert_eq!(
        reader.tags(None, None).await.unwrap()["tags"],
        json!({"#shared":1})
    );
}

#[test]
fn exclusions_are_component_aware_and_fail_closed() {
    let a = Access::new(vec!["/notes/secret".into()], &["work/hr".into()]).unwrap();
    assert!(!a.allows(Some(Path::new("/notes/secret/a.md")), &[]));
    assert!(!a.allows(Some(Path::new("relative.md")), &[]));
    assert!(a.allows(Some(Path::new("/notes/secrets/a.md")), &[]));
    assert!(!a.allows(None, &["#Private/health".into()]));
    assert!(!a.allows(None, &["Work/HR".into()]));
    assert!(!opaque("entry", "/private/file").contains('/'));
}
