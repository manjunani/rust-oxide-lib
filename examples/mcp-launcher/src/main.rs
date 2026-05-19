//! # `mcp-launcher`
//!
//! Hosts Rust Oxide capabilities as **MCP tools** for any MCP-compatible
//! client (Claude Code, OpenAI Apps SDK, etc.).
//!
//! It boots an `oxide-k` kernel, attaches the `BrowserModule` and
//! `MirrorModule` to the bus, registers them as `BusTool`s in the MCP
//! registry, and serves JSON-RPC over stdio. Logs go to **stderr** so
//! they don't pollute the JSON-RPC channel on stdout.
//!
//! ## Wire it into Claude Code
//!
//! ```jsonc
//! {
//!   "mcpServers": {
//!     "rust-oxide": {
//!       "command": "/abs/path/rust-oxide-lib/target/release/mcp-launcher",
//!       "transport": "stdio"
//!     }
//!   }
//! }
//! ```
//!
//! Claude Code will now see four callable tools:
//!
//! * `browser.navigate` — `{"url": "..."}`
//! * `browser.extract` — `{"max_chunk_chars": 800}` (returns Markdown + chunks)
//! * `mirror.query` — `{"sql": "SELECT … FROM mirror_records"}`
//! * `mirror.counts` — `{}`
//!
//! Run with: `cargo run --release -p mcp-launcher` (then drive from MCP
//! client). For a manual smoke test, pipe JSON-RPC lines:
//!
//! ```bash
//! echo '{"jsonrpc":"2.0","method":"initialize","id":1}' | ./target/release/mcp-launcher
//! ```

use std::sync::Arc;

use oxide_browser_sh::kernel::DEFAULT_MODULE_ID as BROWSER_ID;
use oxide_browser_sh::{BrowserModule, BrowserSession, MockBackend};
use oxide_k::module::Module;
use oxide_k::Kernel;
use oxide_mcp_server::{BusTool, McpServer, ToolDescriptor, ToolInputSchema, ToolRegistry};
use oxide_mirror::kernel::DEFAULT_MODULE_ID as MIRROR_ID;
use oxide_mirror::{MirrorModule, MirrorStore, Syncer};
use tracing::Level;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // CRITICAL: log to STDERR — stdout is the JSON-RPC channel.
    tracing_subscriber::fmt()
        .with_max_level(Level::INFO)
        .with_writer(std::io::stderr)
        .with_target(false)
        .init();

    tracing::info!("mcp-launcher starting…");

    // ---- Boot kernel ----------------------------------------------------
    let kernel = Kernel::in_memory().await?;

    // ---- Browser module (mock backend so it works offline) -------------
    let backend = Arc::new(MockBackend::new());
    backend.register_page(
        "https://example.com/",
        "<h1>Hello from Rust Oxide MCP</h1><p>This page came from a MockBackend.</p>",
    );
    let session = Arc::new(BrowserSession::with_default_healing(backend));
    let mut browser = BrowserModule::new(session);
    Module::init(&mut browser, kernel.bus().clone()).await?;
    Module::start(&mut browser).await?;
    // Keep ownership of the module so its listener task doesn't drop.
    let _browser_keepalive = Box::leak(Box::new(browser));

    // ---- Mirror module -------------------------------------------------
    let mirror_store = MirrorStore::in_memory().await?;
    let mut mirror = MirrorModule::new(Syncer::new(mirror_store));
    Module::init(&mut mirror, kernel.bus().clone()).await?;
    Module::start(&mut mirror).await?;
    let _mirror_keepalive = Box::leak(Box::new(mirror));

    // ---- Build the MCP tool registry ----------------------------------
    let mut registry = ToolRegistry::new();

    registry.register(Arc::new(BusTool::new(
        navigate_descriptor(),
        kernel.bus().clone(),
        BROWSER_ID,
        "navigate",
    )));
    registry.register(Arc::new(BusTool::new(
        extract_descriptor(),
        kernel.bus().clone(),
        BROWSER_ID,
        "extract",
    )));
    registry.register(Arc::new(BusTool::new(
        mirror_query_descriptor(),
        kernel.bus().clone(),
        MIRROR_ID,
        "query",
    )));
    registry.register(Arc::new(BusTool::new(
        mirror_counts_descriptor(),
        kernel.bus().clone(),
        MIRROR_ID,
        "counts",
    )));

    tracing::info!(tools = registry.len(), "tool registry ready");

    // ---- Serve MCP over stdio ------------------------------------------
    let server = McpServer::new(registry);
    let stdin = tokio::io::BufReader::new(tokio::io::stdin());
    let stdout = tokio::io::stdout();
    server.run_io(stdin, stdout).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Tool descriptors
// ---------------------------------------------------------------------------

fn navigate_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "browser.navigate".into(),
        description: "Open a URL in the headless browser session.".into(),
        input_schema: ToolInputSchema {
            kind: "object".into(),
            properties: serde_json::json!({
                "url": { "type": "string", "description": "Absolute URL to navigate to." }
            })
            .as_object()
            .cloned()
            .unwrap_or_default(),
            required: vec!["url".into()],
        },
    }
}

fn extract_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "browser.extract".into(),
        description: "Extract clean Markdown + chunked excerpts from the current page.".into(),
        input_schema: ToolInputSchema {
            kind: "object".into(),
            properties: serde_json::json!({
                "max_chunk_chars": { "type": "integer", "description": "Optional max chars per chunk; omit for no chunking." },
                "strip_boilerplate": { "type": "boolean", "description": "Defaults true. Strips nav/footer/cookie phrases." }
            })
            .as_object()
            .cloned()
            .unwrap_or_default(),
            required: vec![],
        },
    }
}

fn mirror_query_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "mirror.query".into(),
        description:
            "Run a read-only SQL query across the local data mirror (SELECT/WITH/PRAGMA only)."
                .into(),
        input_schema: ToolInputSchema {
            kind: "object".into(),
            properties: serde_json::json!({
                "sql": { "type": "string", "description": "SQL query to execute." }
            })
            .as_object()
            .cloned()
            .unwrap_or_default(),
            required: vec!["sql".into()],
        },
    }
}

fn mirror_counts_descriptor() -> ToolDescriptor {
    ToolDescriptor {
        name: "mirror.counts".into(),
        description: "Return per-resource record counts from the mirror.".into(),
        input_schema: ToolInputSchema::empty(),
    }
}
