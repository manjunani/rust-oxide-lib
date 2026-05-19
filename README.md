# Rust Oxide Lib — Sample Agents

This repository ships **runnable example agents** built on top of the [`rust-oxide`](https://github.com/manjunani/rust-oxide) SDK. Read them in order to see how the nine `oxide-*` crates compose into real programs.

## Prerequisites

This workspace uses **path dependencies** to a sibling checkout of `rust-oxide`. Expected layout:

```
<parent>/
├── rust-oxide/             ← the upstream SDK (private)
└── rust-oxide-lib/         ← this repo (private)
```

If your layout differs, edit the `workspace.dependencies` block in `Cargo.toml` to point at your local `rust-oxide` clone (or switch to `git = "https://..."` entries with a deploy key).

Rust toolchain: **stable ≥ 1.85** (pinned via `rust-toolchain.toml`).

### CI prerequisite — `LIB_DEPS_PAT` secret

The CI workflow (`.github/workflows/ci.yml`) checks out `manjunani/rust-oxide` as a sibling at build time. Because the upstream repo is private, the runner needs a token. Create a **fine-grained personal access token** with:

- **Repository access:** `manjunani/rust-oxide` (single-repo scope)
- **Repository permissions:** `Contents: Read`

Then save it as a repository secret named `LIB_DEPS_PAT`:

```bash
gh secret set LIB_DEPS_PAT --repo manjunani/rust-oxide-lib < /path/to/token
```

Once `rust-oxide` is published to crates.io, replace every `path = "../rust_oxide/crates/..."` in `Cargo.toml` with `version = "0.1"` and delete the upstream-checkout step — CI will no longer need the PAT.

## Samples

| Sample | Lines | What it teaches |
|--------|------:|-----------------|
| [`hello-agent`](./examples/hello-agent) | ~110 | Boot the kernel, register a custom module, send `Ping` / observe `Pong`. The smallest useful program. |
| [`news-agent`](./examples/news-agent) | ~250 | Full pipeline: browser → extract → compress → mirror → LLM → XAI → knowledge-graph query. Touches every crate. Zero network deps (mock backends). |
| [`mcp-launcher`](./examples/mcp-launcher) | ~170 | Hosts the browser + mirror modules as MCP tools over stdio JSON-RPC. Wire it into Claude Code with five lines of config. |

## Run them

```bash
# 1. The five-second sanity check
cargo run -p hello-agent

# 2. The "what does this thing actually do" demo
cargo run -p news-agent

# 3. Stand up an MCP server (then drive from Claude Code, or pipe JSON-RPC)
cargo run --release -p mcp-launcher
echo '{"jsonrpc":"2.0","method":"tools/list","id":1}' | ./target/release/mcp-launcher
```

## Reading order if you are evaluating Rust Oxide

1. **Start with `hello-agent`.** It is one file. You will see exactly how the kernel bus moves messages.
2. **Run `news-agent`.** You will see a complete agent loop produce a structured report. Read its source top-to-bottom — each section is commented with which `oxide-*` crate is doing the work.
3. **Skim `mcp-launcher`.** Notice that hooking the kernel into Claude Code is fewer than 20 lines of glue once the modules exist.
4. **Go back to `rust-oxide/USAGE.md`** with this context — the recipes there will now match patterns you have already executed.

## What you will see when you run `news-agent`

```
INFO booting kernel…
INFO scraping url=https://example.com/articles/rust-async
INFO extraction complete chunks=N chars=M
INFO mirrored version=Some(1)
INFO ...

===================================================================
              NEWS AGENT REPORT — 2026-05-17 14:32 UTC
===================================================================

ARTICLES PROCESSED (3):
  • https://example.com/articles/rust-async
    └─ Async Rust in 2026: Tokio dominates, async traits stable, ...
  ...

MIRROR STATE:
  • articles: 3 record(s)

KNOWLEDGE GRAPH (topic = rust):
  • articles:https://example.com/articles/rust-async — Async Rust in 2026
  ...

XAI DECISION LOG (last 3):
  • 14:32:01 | summarise-article | conf=0.90 | scraped + mirrored + summarised
  ...

BROWSER SESSION: 6 actions, 0 healing retries

Done. The agent executed the full pipeline using only mock backends —
swap MockBackend → ChromiumBackend and MockLlmClient → OpenAiClient
to point this exact same code at the live web.
```

That report is the value proposition of Rust Oxide expressed in one stdout dump:
- A real agent loop you can extend.
- Every action explained and audited.
- Zero infrastructure to stand up before you can iterate.

## Going from samples → production

| Mock used | Swap for | What changes |
|-----------|----------|--------------|
| `MockBackend` | `ChromiumBackend::launch()` | Real headless Chromium. Needs Chrome installed. |
| `MockLlmClient` | `OpenAiClient::new(base, key, model)?` | Real LLM calls. Needs an API key. |
| `MirrorStore::in_memory()` | `MirrorStore::open("path.db")` | On-disk persistence across runs. |
| `StaticSource::from_deltas(...)` | A `SyncSource` impl wrapping a generated `oxide-gen` client | Real data flowing in. |
| In-process `LocalMesh` | `TcpMesh::serve(addr)` | Cross-host agent federation. |

No code structure changes — same trait shapes, different concrete impls.

## License

MIT OR Apache-2.0 — same as `rust-oxide`.
