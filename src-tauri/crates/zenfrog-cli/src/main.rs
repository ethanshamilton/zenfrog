use journal_core::db::{
    lance::access::{Access, Reader, Search, Source},
    DbResult, ReadIndex,
};
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{ServerCapabilities, ServerInfo},
    tool, tool_handler, tool_router, ServerHandler, ServiceExt,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use std::{env, path::PathBuf, sync::Arc};

#[derive(Clone)]
struct Server {
    reader: Arc<Reader>,
    tool_router: ToolRouter<Self>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Page {
    limit: Option<usize>,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Lookup {
    id: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Tag {
    tag: String,
}

type Response = Result<String, String>;
fn reply(value: DbResult<Value>) -> Response {
    value
        .map(|v| v.to_string())
        .map_err(|_| "Unable to read journal index".into())
}

#[tool_router]
impl Server {
    #[tool(description = "Count visible journal entries and logs and show the entry date range")]
    async fn journal_stats(&self) -> Response {
        reply(self.reader.stats().await)
    }

    #[tool(description = "List journal previews, newest first. Limit 1–50, default 10.")]
    async fn list_entries(&self, Parameters(p): Parameters<Search>) -> Response {
        reply(self.reader.search(p, Source::Entries).await)
    }

    #[tool(description = "Read a complete journal entry or log by opaque ID")]
    async fn read_entry(&self, Parameters(p): Parameters<Lookup>) -> Response {
        reply(self.reader.read(&p.id).await)
    }

    #[tool(
        description = "Search journal previews by text, date, tags and type. Keyword by default."
    )]
    async fn search(&self, Parameters(p): Parameters<Search>) -> Response {
        reply(self.reader.search(p, Source::Entries).await)
    }

    #[tool(description = "Find log previews by literal text")]
    async fn search_logs(&self, Parameters(p): Parameters<Search>) -> Response {
        reply(self.reader.search(p, Source::Logs).await)
    }

    #[tool(description = "Search chat message previews if enabled at launch")]
    async fn search_chats(&self, Parameters(p): Parameters<Search>) -> Response {
        reply(self.reader.search(p, Source::Chats).await)
    }

    #[tool(description = "Show a daily entry and up to two neighbors on each side")]
    async fn surrounding_entries(&self, Parameters(p): Parameters<Lookup>) -> Response {
        reply(self.reader.surrounding(&p.id).await)
    }

    #[tool(description = "List visible entry and log tags with counts")]
    async fn list_tags(&self, Parameters(p): Parameters<Page>) -> Response {
        reply(self.reader.tags(None, p.limit).await)
    }

    #[tool(description = "Get counts for a visible tag and its descendants")]
    async fn get_tag(&self, Parameters(p): Parameters<Tag>) -> Response {
        reply(self.reader.tags(Some(&p.tag), None).await)
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let command = args
        .next()
        .ok_or("usage: zenfrog-cli <mcp|tool_name> [json]")?;
    let path = PathBuf::from(
        env::var_os("ZENFROG_INDEX").ok_or("set ZENFROG_INDEX to an absolute index path")?,
    );
    let dirs = env::var_os("ZENFROG_EXCLUDE_DIRS")
        .map(|v| env::split_paths(&v).collect())
        .unwrap_or_default();
    let tags = match env::var("ZENFROG_PRIVATE_TAGS") {
        Ok(value) => value.split(',').map(String::from).collect::<Vec<_>>(),
        Err(env::VarError::NotPresent) => vec![],
        Err(e) => return Err(e.into()),
    };
    let mut access = Access::new(dirs, &tags)?;
    access.chats = env::var("ZENFROG_ALLOW_CHATS").as_deref() == Ok("1");
    access.remote_embeddings = env::var("ZENFROG_ALLOW_REMOTE_EMBEDDINGS").as_deref() == Ok("1");
    let reader = ReadIndex::open_existing(&path).await?.reader(access);
    let server = Server {
        reader: Arc::new(reader),
        tool_router: Server::tool_router(),
    };
    let input = args.next().unwrap_or_else(|| "{}".into());
    if args.next().is_some() {
        return Err("expected a single JSON argument".into());
    }
    let result = match command.as_str() {
        "mcp" => {
            server
                .serve(rmcp::transport::stdio())
                .await?
                .waiting()
                .await?;
            return Ok(());
        }
        "journal_stats" => server.journal_stats().await,
        "list_entries" => {
            server
                .list_entries(Parameters(serde_json::from_str(&input)?))
                .await
        }
        "read_entry" => {
            server
                .read_entry(Parameters(serde_json::from_str(&input)?))
                .await
        }
        "search" => {
            server
                .search(Parameters(serde_json::from_str(&input)?))
                .await
        }
        "surrounding_entries" => {
            server
                .surrounding_entries(Parameters(serde_json::from_str(&input)?))
                .await
        }
        "search_chats" => {
            server
                .search_chats(Parameters(serde_json::from_str(&input)?))
                .await
        }
        "search_logs" => {
            server
                .search_logs(Parameters(serde_json::from_str(&input)?))
                .await
        }
        "list_tags" => {
            server
                .list_tags(Parameters(serde_json::from_str(&input)?))
                .await
        }
        "get_tag" => {
            server
                .get_tag(Parameters(serde_json::from_str(&input)?))
                .await
        }
        _ => return Err("unknown journal command".into()),
    }?;
    println!("{result}");
    Ok(())
}
