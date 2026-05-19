//! # `news-agent`
//!
//! A complete, realistic Rust Oxide agent built **entirely from the public
//! APIs**. It demonstrates how the nine crates compose into a single
//! useful binary.
//!
//! ## What it does (end-to-end)
//!
//! 1. Boots a kernel with an on-disk SQLite registry (`./news-agent.db`).
//! 2. Spins up a `MockBackend` browser pre-loaded with three fake news
//!    articles so the demo runs offline.
//! 3. For each article:
//!    a. Navigates to it.
//!    b. Extracts clean Markdown via `oxide-browser-sh::extract_markdown`.
//!    c. Pipes the Markdown through `oxide-compress` to chunk and prune.
//!    d. Persists in the local mirror with full provenance (`source`, `confidence`, `last_synced_at`, `version`).
//!    e. Asks a `MockLlmClient` (swap for `OpenAiClient` in prod) to summarise it.
//!    f. Logs a `Decision` to the XAI ledger explaining what it did and why.
//! 4. Ingests the mirrored rows into an in-memory `oxide-graph` knowledge
//!    graph so cross-article relationships can be queried later.
//! 5. Prints a human-readable report: per-article summary + a graph query
//!    showing every article tagged `topic: rust`.
//!
//! ## Why this is interesting
//!
//! Every layer of the SDK is exercised in ~250 lines of glue. Swap the
//! mock backends for real ones (`ChromiumBackend::launch`, `OpenAiClient`)
//! to point it at the live web.
//!
//! Run with: `cargo run -p news-agent`.

use std::sync::Arc;

use oxide_browser_sh::{extract_markdown, BrowserSession, ExtractOptions, MockBackend, Selector};
use oxide_compress::{chunk_text, strip_metadata};
use oxide_graph::{ingest_record, InMemoryGraph, NodeQuery, RecordRef};
use oxide_k::xai::{Decision, DecisionLog};
use oxide_k::Kernel;
use oxide_llm_orchestrator::{
    ChatResponse, LlmClient, MockLlmClient, PromptTemplate, SummarizeInput,
};
use oxide_mirror::{Delta, MirrorStore};
use serde_json::json;
use tracing::{info, Level};

/// One fake "article" we will scrape, summarise, and store.
struct Article<'a> {
    url: &'a str,
    html: &'a str,
    /// Hand-crafted summary returned by the mock LLM. Swap to a real client
    /// to get genuine completions.
    canned_summary: &'a str,
    topic: &'a str,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_max_level(Level::INFO)
        .with_target(false)
        .init();

    // ---- 1. Kernel + XAI ------------------------------------------------
    info!("booting kernel…");
    let kernel = Kernel::in_memory().await?;
    let xai = DecisionLog::open(kernel.registry()).await?;

    // ---- 2. Mock browser pre-loaded with fixtures -----------------------
    let backend = Arc::new(MockBackend::new());
    let articles = vec![
        Article {
            url: "https://example.com/articles/rust-async",
            html: r#"<html><head><title>Async Rust in 2026</title></head>
                <body><main>
                  <h1>Async Rust in 2026</h1>
                  <p>The async ecosystem has matured. <strong>Tokio</strong> remains the default runtime,
                  while compile times keep improving.</p>
                  <ul><li>Stable async traits</li><li>Faster diagnostics</li><li>Cleaner cancellation</li></ul>
                  <footer>© 2026 Example News</footer>
                </main></body></html>"#,
            canned_summary: "Async Rust in 2026: Tokio dominates, async traits stable, diagnostics faster, cancellation cleaner.",
            topic: "rust",
        },
        Article {
            url: "https://example.com/articles/wasm-frontend",
            html: r#"<html><head><title>WASM Frontends are Eating Vite</title></head>
                <body><main>
                  <h1>WASM Frontends are Eating Vite</h1>
                  <p>Browsers ship faster <em>wasm-bindgen</em> linkers; bundle sizes are competitive with JS.</p>
                  <p>The trade-offs are well understood now: instant SSR via WASI on the edge, plus
                  language choice for the team.</p>
                  <footer>© 2026 Example News</footer>
                </main></body></html>"#,
            canned_summary: "WASM frontends now compete with JS bundlers on size and add WASI-edge SSR + language flexibility.",
            topic: "rust",
        },
        Article {
            url: "https://example.com/articles/llm-routing",
            html: r#"<html><head><title>LLM Routing Patterns</title></head>
                <body><main>
                  <h1>LLM Routing Patterns</h1>
                  <p>Two dominant patterns emerged: <code>cheap-first</code> with escalation, and
                  <code>parallel-then-vote</code>.</p>
                  <p>Both reduce cost without sacrificing accuracy on common queries.</p>
                  <footer>© 2026 Example News</footer>
                </main></body></html>"#,
            canned_summary: "LLM routing patterns: cheap-first with escalation, and parallel-then-vote — both cut cost without losing accuracy.",
            topic: "llm",
        },
    ];
    for a in &articles {
        backend.register_page(a.url, a.html);
    }

    let session = BrowserSession::with_default_healing(backend.clone());

    // ---- 3. Mirror + Graph ---------------------------------------------
    let store = MirrorStore::in_memory().await?;
    let graph = InMemoryGraph::new();

    // ---- 4. Mock LLM (queued responses, one per article) ---------------
    let canned: Vec<ChatResponse> = articles
        .iter()
        .map(|a| ChatResponse {
            content: a.canned_summary.to_string(),
            tool_calls: Vec::new(),
            model: "mock-summariser".into(),
            usage: None,
        })
        .collect();
    let llm: Arc<dyn LlmClient> = Arc::new(MockLlmClient::new(canned));

    // ---- 5. Per-article pipeline ---------------------------------------
    let mut summaries: Vec<(String, String)> = Vec::new();
    for article in &articles {
        info!(url = %article.url, "scraping");
        session.navigate(article.url).await?;
        let html = session.backend().html().await?;

        // Extraction (HTML → Markdown, boilerplate stripped, chunked).
        let extracted = extract_markdown(
            &html,
            &ExtractOptions {
                max_chunk_chars: Some(280),
                strip_boilerplate: true,
            },
        );
        let condensed = strip_metadata(&extracted.markdown);
        let chunks = chunk_text(&condensed, 220);

        info!(
            chunks = chunks.len(),
            chars = condensed.chars().count(),
            "extraction complete"
        );

        // Persist to the mirror.
        let payload = json!({
            "url": article.url,
            "title": extracted.title,
            "markdown": condensed,
            "chunks": chunks,
            "topic": article.topic,
        });
        let delta = Delta::upsert("articles", article.url, payload.clone(), "news-agent")
            .with_confidence(0.92);
        let outcome = store
            .apply_delta(&delta, &oxide_mirror::LastWriteWins)
            .await?;
        info!(version = ?outcome.version, "mirrored");

        // Ingest into the knowledge graph.
        ingest_record(
            &graph,
            RecordRef {
                resource: "articles",
                record_id: article.url,
                payload: &payload,
                source: "news-agent",
            },
        )
        .await?;

        // Summarise with the LLM.
        let req = PromptTemplate::Summarize.build_request(
            "mock-summariser",
            &SummarizeInput {
                text: condensed.clone(),
                target_words: 30,
                focus: Some("key takeaways".into()),
            },
        );
        let resp = llm.complete(req).await?;
        let summary = resp.content.trim().to_string();
        summaries.push((article.url.to_string(), summary.clone()));

        // XAI: log what happened and why.
        xai.log(
            &Decision::new(
                "news-agent",
                "summarise-article",
                "scraped + mirrored + summarised",
            )
            .with_inputs(json!({
                "url": article.url,
                "extracted_chars": condensed.chars().count(),
                "chunks": chunks.len(),
            }))
            .with_output(json!({
                "summary": summary,
                "mirror_version": outcome.version,
                "model": resp.model,
            }))
            .with_confidence(0.9),
        )
        .await?;
    }

    // ---- 6. Final report ------------------------------------------------
    println!();
    println!("===================================================================");
    println!(
        "              NEWS AGENT REPORT — {}",
        chrono::Utc::now().format("%Y-%m-%d %H:%M UTC")
    );
    println!("===================================================================\n");

    println!("ARTICLES PROCESSED ({}):", summaries.len());
    for (url, summary) in &summaries {
        println!("  • {url}");
        println!("    └─ {summary}\n");
    }

    println!("MIRROR STATE:");
    let counts = store.record_counts().await?;
    for (resource, n) in counts {
        println!("  • {resource}: {n} record(s)");
    }
    println!();

    println!("KNOWLEDGE GRAPH (topic = rust):");
    let rust_articles = NodeQuery::label("articles")
        .property_eq("topic", json!("rust"))
        .run(&graph)
        .await?;
    for node in &rust_articles {
        println!(
            "  • {} — {}",
            node.id,
            node.properties
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("<no title>")
        );
    }
    println!();

    println!("XAI DECISION LOG (last {}):", xai.count().await?);
    for d in xai.recent(10).await? {
        println!(
            "  • {} | {} | conf={:.2} | {}",
            d.timestamp.format("%H:%M:%S"),
            d.action,
            d.confidence,
            d.rationale
        );
    }
    println!();

    // Spot-check that the browser session also recorded its actions.
    let stats = session.stats();
    println!(
        "BROWSER SESSION: {} actions, {} healing retries",
        stats.history.len(),
        stats.healing_retries
    );

    // Tease the click selector for the second article (proves selectors compile).
    let _ = Selector::role_named("heading", "Async Rust in 2026");

    println!("\nDone. The agent executed the full pipeline using only mock backends —");
    println!("swap MockBackend → ChromiumBackend and MockLlmClient → OpenAiClient");
    println!("to point this exact same code at the live web.");
    Ok(())
}
