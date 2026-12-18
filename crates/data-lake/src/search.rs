//! Mixed Chinese/English tokenization shared by indexing and queries.
//!
//! Mirrors the workspace's established wiki strategy: non-Han alphanumeric
//! runs become lower-cased words, Han runs are segmented with `jieba-rs`
//! search mode. The dictionary version is pinned in Cargo.lock.

use std::collections::HashMap;
use std::sync::LazyLock;

use jieba_rs::Jieba;

static JIEBA: LazyLock<Jieba> = LazyLock::new(Jieba::new);

fn is_han(ch: char) -> bool {
    matches!(ch as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af)
}

pub fn tokenize(text: &str) -> Vec<String> {
    let mut runs: Vec<(bool, &str)> = Vec::new();
    let mut start: Option<usize> = None;
    let mut run_is_han = false;
    for (pos, ch) in text.char_indices() {
        let kind = if is_han(ch) {
            Some(true)
        } else if ch.is_alphanumeric() {
            Some(false)
        } else {
            None
        };
        match kind {
            Some(is_han_kind) => match start {
                None => {
                    start = Some(pos);
                    run_is_han = is_han_kind;
                }
                Some(_) if is_han_kind == run_is_han => {}
                Some(s) => {
                    runs.push((run_is_han, &text[s..pos]));
                    start = Some(pos);
                    run_is_han = is_han_kind;
                }
            },
            None => {
                if let Some(s) = start.take() {
                    runs.push((run_is_han, &text[s..pos]));
                }
            }
        }
    }
    if let Some(s) = start {
        runs.push((run_is_han, &text[s..]));
    }
    let mut tokens = Vec::new();
    for (han, run) in runs {
        if han {
            for token in JIEBA.cut_for_search(run, true) {
                tokens.push(token.word.to_string());
            }
        } else {
            tokens.push(run.to_lowercase());
        }
    }
    tokens
}

/// Space-delimited token string stored in `dl_assets.search_tokens`.
pub fn index_text(text: &str) -> String {
    tokenize(text).join(" ")
}

/// Token frequency map used for lightweight ranking.
pub fn term_counts(text: &str) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for token in tokenize(text) {
        *counts.entry(token).or_insert(0) += 1;
    }
    counts
}

pub fn query_tokens(query: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in tokenize(query) {
        if !out.contains(&token) {
            out.push(token);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_english_and_chinese() {
        assert_eq!(tokenize("GWAS study, 2024"), vec!["gwas", "study", "2024"]);
        let tokens = tokenize("全基因组关联分析");
        assert!(tokens.contains(&"基因组".to_string()), "{tokens:?}");
        let tokens = tokenize("BRCA1基因突变");
        assert!(tokens.contains(&"brca1".to_string()));
        assert!(tokens.contains(&"基因".to_string()));
    }
}
