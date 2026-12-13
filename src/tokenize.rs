//! Shared tokenization: the same functions feed HRR atom generation and FTS
//! query construction, so lexical recall can't diverge between the two.

/// Lowercase, strip punctuation (replacing it with spaces), collapse
/// whitespace. Used for content dedupe hashes and FTS query terms.
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_space = true; // collapse leading whitespace too
    for c in text.chars().flat_map(|c| c.to_lowercase()) {
        if c.is_alphanumeric() || c.is_whitespace() {
            if c.is_whitespace() {
                if !prev_space && !out.is_empty() {
                    out.push(' ');
                }
                prev_space = true;
            } else {
                out.push(c);
                prev_space = false;
            }
        }
        // punctuation: dropped entirely
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Tokenize normalized text into terms.
pub fn tokenize(text: &str) -> Vec<String> {
    normalize(text)
        .split(' ')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// Consecutive term pairs joined with `_`, e.g. `["blue vespa"] -> ["blue_vespa"]`.
pub fn bigrams(tokens: &[String]) -> Vec<String> {
    tokens
        .windows(2)
        .map(|w| format!("{}_{}", w[0], w[1]))
        .collect()
}

/// Build an FTS5 MATCH expression: each token double-quoted (safe against
/// FTS syntax) and OR-joined. Empty input yields `""` (callers skip FTS then).
pub fn fts_query(text: &str) -> String {
    tokenize(text)
        .iter()
        .map(|t| format!("\"{}\"", t))
        .collect::<Vec<_>>()
        .join(" OR ")
}
