# Changelog

## v0.1.0 — 2026-12-13

Initial release.

- HRR phase-vector core: bind/bundle/superpose over u16-quantized vectors,
  `HRR1` magic + dim header, `sqrt(dim)` superposition ceiling enforced.
- SQLite storage (WAL, FTS5 index + triggers, meta table with embed-model
  validation), single writer + thread-local read connections.
- Hybrid retrieval: FTS5 BM25 + embedding cosine + HRR similarity, RRF-fused,
  trust-gated (`min_trust` in SQL).
- Embedding modes: local fastembed/candle MiniLM-L6-v2 (384-dim, default),
  external OpenAI-compatible HTTP (`.env`), or disabled.
- Fenced recall (`Fenced`): escaped + delimiter-forgery-neutralized hit text.
- Contradiction scan with wall-clock budget.
- CLI `holo` (add/search/probe/forget/trust/stats/backup/mcp) and MCP stdio
  server `holo-mcp` (memory_add/memory_search/memory_probe/memory_forget).
- CI (fmt, clippy `-D warnings`, release build, tests incl. gated local-model
  test) and tag-triggered release binaries.