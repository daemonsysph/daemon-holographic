# daemon-holographic

Holographic memory for AI agents: Holographic Reduced Representations (HRR)
phase-vector algebra plus optional dense embeddings, stored in SQLite and
served through a hand-rolled CLI and an MCP stdio server. No daemon, no
network required at runtime — the default embedder runs fully local.

- **HRR core** — bind/bundle/superpose over u16-quantized phase vectors
  (512-dim default, ~1 KiB per vector, `HRR1`-magic header validated on decode).
- **Hybrid retrieval** — FTS5 BM25 + embedding cosine + HRR similarity,
  RRF-fused, trust-gated.
- **Embeddings, three modes** — built-in local MiniLM (fastembed/candle,
  384-dim), external OpenAI-compatible HTTP endpoint (`.env`), or disabled
  (HRR-only).
- **Fenced recall** — every recalled string crosses the API boundary as a
  `Fenced` value: `<`/`>` escaped, delimiter-forgery neutralized, header
  prepended, so stored facts cannot masquerade as instructions.
- **Ship it three ways** — library crate, `holo` CLI, `holo-mcp` MCP server.

## Architecture

| Module | Role |
|---|---|
| `src/hrr.rs` | Phase-vector algebra: `bind`, `bundle`, superposition ceiling `sqrt(dim)` (22 at 512-dim) |
| `src/store.rs` | SQLite (WAL): facts + FTS5 index, meta table, single writer + thread-local read connections |
| `src/embed.rs` | `Embedder` trait; `LocalEmbedder` (candle MiniLM), `ExternalEmbedder` (OpenAI-compatible), `NullEmbedder` |
| `src/retrieve.rs` | Hybrid search, RRF fusion, contradiction scan, `Hit { id, content: Fenced, score, trust }` |
| `src/fence.rs` | `Fenced` injection fence |
| `src/mcp.rs` | MCP stdio JSON-RPC 2.0 handler (pure function over `Memory`) |
| `src/bin/holo.rs` | CLI |
| `src/bin/holo-mcp.rs` | MCP server binary (stdin/stdout line protocol) |
| `src/config.rs` | `Config::from_env` (`.env` + `HOLO_EMBED_*`), `Config::defaults` |
| `src/clock.rs` | Injectable `Clock` (`SystemClock`, `TestClock`) for deterministic timestamps |
| `src/tokenize.rs` | Tokenizer feeding the HRR encoder |

Deliberate v1 limits: no relation triples (phase add is commutative; facts
are entity-anchored), no materialized banks (query-time bundling only), no
ANN index (linear scans, fine to ~100k facts), sync API only.

## Build

Requires [rustup](https://rustup.rs) with stable. `rusqlite` is bundled, so a
C compiler is needed on Linux (cc) — on Windows the MSVC toolchain or MinGW
both work.

```sh
cargo build --release          # -> target/release/holo.exe, holo-mcp.exe
cargo test                     # full suite (no model download)
HOLO_TEST_EMBED=1 cargo test --test embed_local   # gated: downloads ~22 MB MiniLM weights once
```

### Local CI

`scripts/ci.ps1` runs the full gate loop locally (fmt check, clippy
`-D warnings`, release build, tests incl. the local-model test):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\ci.ps1
```

GitHub Actions is the fallback (runners have queued-minute and concurrency
limits): `ci.yml` runs on pull requests or manual dispatch only; `release.yml`
builds binaries on `v*` tags.

Feature `local-embed` (default) pulls in fastembed/candle for the built-in
embedder. `cargo build --no-default-features` produces an HRR-only binary.

### Building on this machine (no MSVC)

`RUSTUP_HOME=C:\Users\haxxor\prog\tools\rust\rustup`,
`CARGO_HOME=C:\Users\haxxor\prog\tools\rust\cargo`, default toolchain
`stable-x86_64-pc-windows-gnu`. The gnu toolchain's self-contained stub
linker and dlltool fail to spawn their helpers here, so
`%CARGO_HOME%\config.toml` overrides `-C linker`/`-C dlltool` to the WinLibs
MinGW at `C:\Users\haxxor\prog\tools\mingw` (see the tool map at
`C:\Users\haxxor\prog\tools\AGENTS.md`). Builds run through PowerShell in
this shell environment.

## CLI

```
holo [--db <path>] <command> [args] [--flags]

add <text> [--entities a,b] [--category c] [--trust 0.9]   store a fact, prints its id
search <query> [--limit N] [--min-trust T]                 hybrid search, prints "#id [trust] content"
probe <entity> [--limit N]                                 facts about an entity, HRR-ranked
forget <id>                                               delete a fact
trust <id> <delta>                                        adjust trust
stats                                                     JSON: fact count, by category, embed model
backup <path>                                            SQLite backup
mcp                                                      MCP stdio server (same as holo-mcp)
```

Default DB: `./daemon-holographic.db` (override with `--db` or `HOLO_DB`).

## MCP server

`holo-mcp` speaks MCP over stdio (JSON-RPC 2.0, one line per message).
Register it with any agent that supports custom MCP servers:

```json
{
  "mcpServers": {
    "holographic": {
      "command": "C:/path/to/target/release/holo-mcp.exe",
      "env": { "HOLO_DB": "C:/agents/memory.db" }
    }
  }
}
```

Tools: `memory_add(content, entities?, category?, trust?)`,
`memory_search(query, limit?, min_trust?, category?)`,
`memory_probe(entity, limit?)`, `memory_forget(id)`.

## Embedding configuration

| Mode | Activation |
|---|---|
| Local MiniLM (default) | feature `local-embed` on (default build) |
| External OpenAI-compatible | all four `HOLO_EMBED_BASE_URL`, `HOLO_EMBED_API_KEY`, `HOLO_EMBED_MODEL`, `HOLO_EMBED_DIM` set (`.env` or environment) |
| Disabled | `--no-default-features` build, or embedder outage at write time (facts store NULL vectors, search falls back to HRR + FTS) |

Embedder outages never fail a write — they log once and degrade to
HRR-only retrieval.

## Library

```rust
use daemon_holographic::{AddOptions, Config, Memory};

let mem = Memory::open(Config::defaults("agent-memory.db"))?;
let id = mem.add("Alice rides a blue Vespa to the beach", AddOptions::default())?;

for hit in mem.search("vehicle", Default::default())? {
    println!("#{} [{}] {}", hit.id, hit.trust, hit.content);
}
```

## Trust gate

Every fact carries trust in `[0, 1]` (default 1.0). `search`/`probe` apply
`min_trust` in SQL, so low-trust recall stays invisible until promoted.

## License

MIT — see [LICENSE](LICENSE).